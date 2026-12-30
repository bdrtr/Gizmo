# Capability gaps — what the engine cannot do yet, measured

**Status:** measured, not estimated. **Written:** 2026-08-23; items closed since are marked in
place, each with the measurement that closed it. **Last pass:** 2026-11-02.

## What this is

Between 2026-08-22 and 2026-08-23 a demo suite was built in `demo/src/bin/`, one capability at a
time, under one rule: **do not hide where the engine falls short — write the shortfall into the
demo's header, with a measurement.** This file is the aggregate of those headers. Every claim
below names the demo that measured it, so it can be re-run rather than believed.

The sweep also found **eight real engine defects**, **three complete subsystems wired to nothing**,
and one behaviour whose own source comment described it backwards; they are listed at the bottom.

Read this next to `ENGINE.md` §3 (roadmap). It is not a wishlist: it is the list of things a game
built on this engine would reach for and not find, ranked by how much each one blocks.

### Scale of the gap

A nine-agent inventory (2026-08-22) over a 412-item reference corpus of 3D and ECS capabilities
classified them as **73 easy · 112 medium · 132 hard · 94 out of reach** (20 already covered).
"Out of reach" means the engine had no path at all, and those 94 were dominated by the
capabilities in section A.

**Section A as of 2026-11-02:** sprites (A1), text (A2), extrusion (A4), reflection probes (A5),
split screen (A5b), area lights / cookies / soft and contact shadows (A7) and motion blur (A7c) are
closed, occlusion culling (A7b) since 2026-11-05, and a game's own surface is drawn through the G-buffer
since 2026-11-11 (A3; a pipeline of its own stays forward). MSAA is declined by decision (A6). A8's three closed: runtime component definition 2026-11-08, system
hot-patching 2026-11-09, and the render world 2026-11-10 — the frame drawn from a copy on a render
thread, with what a game adds on the stage and cameras that draw into textures. Planar reflections
(A7d) closed 2026-11-06. The
2026-08-22 counts above are that day's inventory and were not re-run.

---

## A. Whole capabilities that do not exist

These are not missing knobs. Each one closes off a whole category of work.

### A1. 2D / sprite pipeline — **the engine draws sprites since 2026-11-01**

Until then there was no sprite, no 2D camera, no 2D transform stack, and every 2D and
UI-adjacent capability had no path. Demos that ran into this: `texture`, `parallel_query` (the
reference version moves 128 sprites; the demo had to become 3D cubes), `removal_detection`.

**What exists now.** `gizmo-renderer::sprite` — an image library (`SpriteImageId`, `Linear` or
`Nearest` sampling) and a pass — plus a `Sprite` component, drawn by **both** hosts through one
shared `gizmo::systems::render::record_sprites`. The "2D camera" turned out not to need a new
type: the existing `ProjectionMode::Orthographic` looking down `-Z` is one, and the "2D transform
stack" is the 3D one restricted to a plane — a world sprite lies in its entity's local XY plane.

| | |
|---|---|
| world space (entity's XY plane, follows `GlobalTransform`) | yes, **depth-tested**, no depth write |
| screen space (window pixels, top-left origin) | yes |
| draw order | `layer`, then back to front (world), then entity order |
| sprite sheets | `uv_rect`, `with_frame` / `set_frame` for a regular grid |
| flip, tint, fractional anchor | yes |
| `IsHidden` (and inherited) | yes |
| batching | one draw call per run of consecutive same-image sprites |
| screen sprites / text / UI backgrounds after tone mapping | yes, since the same day — see below |
| ~~mipmaps, atlas packing~~ | **closed 2026-11-07:** a `SpriteFilter::Linear` image has mipmaps, built weighted by alpha and in linear light; `Renderer::load_sprite_atlas` packs a set into one texture with their edges repeated into a margin, and `Sprite::from_region` draws one. A cell of a `Linear` sheet not loaded as an atlas is drawn from its own texels at any size (since 2026-12-22: its edges are pulled in to their centres, at the level sampled — until then every tile of a map showed a line of its neighbour in the set); its mipmaps still mix cells that do not start on a multiple of their own size. |
| sprite-sheet animation (`SpriteAnimation`, advanced by both draw paths) | yes, since 2026-11-01 |
| `Tilemap` (one tileset, one entity, one draw call; both draw paths) | yes, since 2026-11-01 |
| collision from a tilemap (`tilemap_collider`: solid tiles → merged static boxes) | yes, since 2026-11-01 |
| 2D shapes (`Collider::{polygon_2d, polyline_2d, circle_2d, rect_2d}`) on planar bodies (`RigidBody::planar_xy`) | yes, since 2026-11-01 — 3D shapes confined to the plane, one solver |
| one-way (jump-through) platforms (`Collider::one_way`) | yes, since 2026-11-01 |
| a side-on character on one-way platforms (`CharacterController`: jump through, land, `drop_through_timer`) | yes, since 2026-11-01 |
| **a separate 2D solver** | **no, by decision** — see §C9 |

Measured (`sprites_reach_the_frame_in_place_in_order_and_behind_walls`): a world sprite behind a
wall changes **0** pixels, and **784** with `CompareFunction::Always` in the world pipeline; two
overlapping world sprites spawned near-first come out right, and **890** pixels wrong with the
depth key reversed. Demo: `sprite_2d` — parallax, a sprite sheet, collection via `IsHidden`, a HUD.

**The HUD is drawn after tone mapping** (`gizmo-renderer::overlay`, same day). Screen sprites,
screen text and UI backgrounds used to go into the HDR target with the world, so they were
exposed, bloomed, tone-mapped and vignetted: an opaque `(0, 1, 0)` screen sprite read back as
`(0, 219, 0)`. They are now drawn onto the final image inside `Renderer::run_post_processing` —
the one function every output of both hosts goes through — and read back as `(0, 255, 0)`. World
sprites and labels stay in the HDR pass, lit and occluded with the scene.

A correction to the first version of this entry, which blamed tone mapping for the demo's
energy bar coming out mint: most of that was the colour itself. `Sprite::color` is **linear**, and
`(0.35, 0.9, 0.45)` is sRGB `(160, 243, 179)` — mint, whatever the pipeline does with it.

### A2. Text / font rendering — **the engine draws glyphs since 2026-08-24**

Until then nothing drew a glyph in world space or screen space except `egui`, which is a
debug/editor UI layer rather than a game text system: no font asset, no text mesh, no layout, no
rich text, no world-space labels. Every demo in the sweep that wanted a label used an `egui` panel,
which is why they all looked like debug overlays. This was the gap the project owner named as the
first to close.

**What exists now.** `gizmo-renderer::text` — a font library, a glyph atlas, layout — plus a `Text`
component with two spaces, nine anchors and a colour, drawn by **both** hosts through one shared
pass (`gizmo::systems::render::record_text`, which `gizmo-studio` calls rather than copying).

| | |
|---|---|
| screen space (window pixels, top-left origin) | yes |
| world space (camera-facing quad) | yes, **depth-tested** — a label behind a wall is behind it |
| anchors | nine |
| lines | `\n`, and `Text::max_width` wraps where Unicode allows (spaces, hyphens, between ideographs, between Thai, Lao, Khmer and Burmese words), or between characters for a stretch too long to fit — since 2026-11-07 |
| kerning | from the face's `GPOS`, or its `kern` table if it has only that, since 2026-11-06 |
| per-line alignment (`TextAlign`) | yes, since 2026-11-01; by default each line on the side it starts on, since 2026-11-06 |
| shaping and bidi | yes, since 2026-11-06 (`harfrust`, `unicode-bidi`); see below |
| rich text | colour, size and face per span, `Text::rich` and `Span`, since 2026-11-07 |
| vertical text | `Text::in_columns`, `FontLibrary::layout_vertical`: top to bottom, columns from the right, `vert` forms; Latin on its side and Han, kana and Hangul standing, by range, or `.upright()` for all standing. Since 2026-11-07 |
| font fallback | a chain of faces tried per character (`Renderer::add_font_fallback`), since 2026-11-03 |
| finding a font | `Renderer::load_system_font` — `GIZMO_FONT`, then the platform's usual sans faces (`SYSTEM_FONT_PATHS`, per OS), since 2026-11-03; still no bundled face (a licensing call) |

**Shaping and bidi, 2026-11-06.** `text/shape.rs` runs each line through `unicode-bidi`, cuts it
wherever the face or the script changes, and shapes each piece with `harfrust`. Arabic letters join,
Devanagari vowels move and conjuncts form, right-to-left and mixed lines are ordered, marks sit where
`GPOS` puts them, and kerning comes from `GPOS`, which is the only kerning Noto Sans has: the bundled
font was drawn unkerned until now, so existing text changes width slightly.

Latin text gets no ligatures. Noto Sans's `fi` hides the dot of the i, which in Turkish is the
difference between two letters, and it has no Turkish entry a language setting could select. There is
no language setting, so `locl` lookups see a face's defaults. Vertical text is `Text::in_columns`: Latin lies on its side, unless `.upright()`. Bidi and shaping are checked by glyph
ids and positions against subsets of Noto faces in `text/fixtures`, and Arabic, Hebrew, Devanagari, Thai
and Turkish were looked at once in a desktop frame, not in a browser or on a phone.

Looking caught what the glyph tests could not: **a fallback face came out too small.** A size means a
face's height from ascent to descent, Noto Sans Arabic is 2.1 em tall against Noto Sans's 1.4, so at the
same number its letters were two thirds as big beside Latin. `PositionedGlyph::px` now carries the size
that gives a fallback the em of the text's own face.

Measured in release, on one machine: 200 short HUD strings take 1.44 ms the first time and 15 µs once
remembered, a wrapped 510-character paragraph 0.97 ms and 0.5 µs. That is why `FontLibrary` keeps up
to 256 recent layouts per style. **The cost is size:** `demo-web` went from 16.58 to 17.36 MB
(4.94 → 5.18 MB gzipped, +4.9 %) before `wasm-bindgen` and `wasm-opt`.

Measured: the same scene with and without text differs in **869/16 384** pixels; a string anchored
at (8, 8) changes **869** pixels in the top-left quadrant and **0** in the bottom-right (the
assertion a flipped y axis fails); a world label behind a wall changes **0**, and **1 589** with
`CompareFunction::Always` in the world pipeline's place.

**Three things had to exist that did not.** The rasteriser (`ab_glyph`, sealed — no foreign type on
a `pub` signature, and already in the lockfile through winit's Wayland decorations); a **font for
the tests**, since the repository ships none and a typeface is a licensing decision rather than a
technical one — so `text::synthetic` builds a real TrueType file in memory with known metrics, and
every assertion is a derivation rather than a measurement of somebody else's face; and the atlas's
shelf packer, whose placement is checked for overlap as a property rather than by sampling.

**`gizmo-ui` is connected to it (same day, second commit).** The crate computed boxes and drew
nothing from the day it was written — its own docs said *"this crate emits no vertices and no draw
calls"* and *"`BackgroundColor` is written and never read"*. Both are now false, and the bridge is
small because both halves already spoke the same units: `Node` publishes absolute window-pixel
rects and `TextSpace::Screen` takes them. `BackgroundColor` is painted as a solid quad — through
the *text* pipeline, because the atlas carries a fully-opaque patch, so a background costs no
pipeline and no second buffer — and a `Text` on the same entity is placed in that node's box, its
own anchor choosing the corner. The bridge lives in the facade and cannot live anywhere else:
`gizmo-ui` sits above `gizmo-app`, so the renderer cannot see a `Node`.

Measured: a 60×30 node with a background changes **1 978/16 384** pixels (1 800 is the rectangle,
the rest is bloom) and **0** with the quad not queued; a label authored at (100, 100) and given a
box at (10, 10) changes **221** pixels inside the box and **0** outside it — and drawing at its
authored position instead is what the outside count catches.

**Still missing, and named rather than discovered later.** No default font — a `Text` whose face was
never loaded draws nothing rather than substituting one. Text is drawn into the HDR target before
tone mapping, so it is exposed and bloomed with the rest of the frame: right for a world label, and
the first thing to revisit when there is a post-tonemap pass to hang UI on. **No z-order**: the
paint order was global — every background, then every glyph — so a label was always above every
panel (**closed 2026-11-02:** `ZIndex`, inherited down the tree, paints and hit-tests layer by layer;
within a layer, trees in the order they were spawned — by the game world's allocator's birth
numbers (`Entities::birth`, handed to a render world's copy as `UiRoots`) since 2026-12-09; by
`Entity` before, which orders a recycled id (a higher
generation) after every fresh one, so a screen spawned after another was taken off painted its
first nodes over its later ones: Sovereignty's match settings had their panel over their own Start
and Back;
only the front layer under the cursor is hovered; an absolutely-positioned root now honours its
`inset`, which it silently ignored, so a dialog can be placed at all); and no widget beyond "a box with a colour and a label". (Keyboard and gamepad focus
exist since 2026-11-02 — `UiNavigation` — and so does clipping: a node with `ClipContent` cuts its
own label and every descendant's background and label to its box, trimming glyph quads and their
texture coordinates on the CPU, so it costs no draw call. Tested on the quad arithmetic, on a
three-glyph string cut to one, and on nested clippers intersecting; `ui_layout`'s fourth button is
cut at its edge. Scrolling followed the same day: `Scroll` offsets a node's children, clamps to
their extent and clips them; the wheel drives it, and a clipped-out button takes no clicks. No
scrollbar is drawn and nothing drags it.) (Click events exist since 2026-11-02:
`ButtonBundle`'s `Clicked` is `true` for the one frame a press on the button is released on it.)

### A3. User-authored shaders — **closed 2026-11-11**: a game's surface is drawn deferred

`MaterialType` was a fixed enum: a game could not add a variant, supply its own WGSL, or attach its
own uniform block. `MaterialType::Custom(MaterialId)` closes that, with
`MaterialRegistry::register` minting the id and `CustomMaterial::from_wgsl` compiling the shader
against the engine's contract — the same composer the engine's own shaders use, so `#import` and
`#{INSTANCE_GROUP}` work in a game's WGSL too.

**A game's surface, lit by the engine, through the G-buffer: 2026-11-11.** Until then a material of
the game's own was a whole pipeline, drawn forward after the deferred resolve, so it took no SSAO, SSR,
SSGI or decals and wrote no velocity. `MaterialType::CustomSurface(SurfaceId)` draws a
`SurfaceMaterial`: the game writes `fn material_surface(input: SurfaceInput) -> Surface` in WGSL —
`gizmo::surface` has both types, `gizmo::material::standard_surface` is what `Pbr` draws there — and
`Renderer::add_surface_material(label, wgsl)` composes it into the engine's own `gbuffer.wgsl` and
`shader.wgsl` in place of the engine's material. So it is written to the G-buffer exactly as `Pbr` is,
with the depth prepass cutting where the surface cuts, and lit by the same forward shader wherever a
draw is forward: the browser, a phone (its `DETAILS` and `LOBES` tiers), the editor viewport, a
transparent surface, glass. Routed as `Pbr` (`Routing::surface`), with its own batch. A WGSL error is
`SurfaceError::Compose` with the compiler's text, not a panic. Measured
(`a_custom_surface_is_drawn_as_the_engines_material_is`): a surface returning `standard_surface(input)`
draws `Pbr`'s frame **to the byte**, opaque and transparent, and the same G-buffer albedo; one painting
the cube red writes (243, 63, 63, 0) into it, which is 0.9/0.05 in sRGB and metalness 0; an id with
nothing behind it draws nothing, its shadow included (1304 pixels leak without that). The same frames
are the same to the byte on the forward-only path too (`--cfg gizmo_forward_only`), the surface on the
`DETAILS` tier and `Pbr` on the plain one. They were not at first: every pixel of the cube differed,
because the surface's shader was composed with its probe defs' `false` left in, and `#ifdef` asks only
whether a name is there; `a_false_def_leaves_its_code_out_of_a_surface` holds that where CI can see
it. Ten mutations, all caught: routing it forward, the G-buffer or the forward pass ignoring it, a
dangling id falling back, casting, roughness read from the wrong slot, a `false` def kept, the plain
tier taking the face, and the two rebuilds below; two more in the editor viewport.

What the earlier version of this entry measured is still true and was the wrong question. The G-buffer
had no room for a custom material's *own* channel (28 of 32 bytes then; six targets and 48 bytes a
sample now, the native device asks for more), but a surface brings none: it fills the channels every lit
draw fills. The game's group-1 room is unchanged, and a surface that means something else by it declares
the group itself instead of importing `gizmo::material` (`a_surface_can_mean_its_own_group_1`). Its
binding 6 has to hold a `MaterialParams` at least, 48 bytes, since the wireframe overlay and the debug
views draw the group with the engine's shaders; `AssetManager::material().build` says so instead of a
validation error at that draw.

Two things it found on the way. **The editor viewport drew a `Custom` material with the engine's lit
shader**: its loops never read `Routing::custom`, and that shader reads the flag a custom material
carries as "skip the lights". It draws both kinds now, from the registry, and an unregistered id draws
nothing there too (`a_games_own_materials_are_drawn_in_the_viewport_as_the_game_draws_them`). And
**a hot reload never reached the deferred path**: `rebuild_pipelines` rebuilt everything but the
G-buffer, prepass, environment-sky and lighting pipelines, so a reloaded `gbuffer.wgsl` or
`deferred_lighting.wgsl` changed nothing in a running studio. They are rebuilt now, and every
registered surface after them, from the WGSL it keeps
(`a_hot_reload_rebuilds_the_deferred_pipelines_and_every_surface`).

A surface's shadow is cut where the surface is, as of the same day: see the cut-out entry under A7,
which closed for the engine's own cut-outs at the same time.

**There is also no spare bind group**, measured the same way: native asks for
`max_bind_groups: 6` and spends 5 (`0` scene, `1` material, `2` shadow, `3` skeleton, `4`
instance); the web asks for 4 and spends 4. A design giving a custom material its own group would
work on the desktop and fail to compile a shader in the browser. The room is inside group 1 —
seven entries, four of them textures, whose meaning a custom shader redefines.

Measured in `custom_material`, three spheres rendered alone: mean and standard deviation separate
PBR / `Unlit` / custom weakly (200.97/28.89, 216.64/12.16, 192.97/31.05), but the FFT of each
sphere's vertical brightness profile does not — the custom material's dominant cycle carries
**854.5 power, 13.3 % of its spectrum, against PBR's 99.8**. It casts shadows like PBR (408 ground
pixels against 374), which took its own fix: a custom material routes as `unlit`, and the shadow
pass dropped everything `unlit && !baked_lit`, so `CustomMaterial::casts_shadows` would have been a
field that read true and did nothing. An id with nothing behind it draws **nothing** rather than
falling back to PBR; restoring the fallback leaks 5770/16384 pixels, which is what the guard test
measures.

**Choosing the forward path for a built-in material: tried and removed, 2026-11-06.** Measured in
`deferred_rendering`, it meant changing the material type. `Material::with_forward` was built and removed
the same day, before any release. A PBR material fits the G-buffer entirely, and TAA, motion blur, SSR,
SSGI and SSAO all need it there, so it had to stay in. The forward pass then only drew a lesser copy over
the deferred result: no decals, no SSAO on its own surface, no PCSS then (it has the sun's since 2026-11-11), and its pixels shaded twice. Bringing
those three across would have made it the same picture at twice the cost. A material goes forward when the
G-buffer cannot hold it: blended, unlit, baked-lit, water, custom.

What the attempt uncovered stayed, because the browser, Android, transparent surfaces and the editor
viewport are all drawn by `shader.wgsl`.

**The forward shader reads the whole material, same day.** It read the base colour and nothing else, so
normal, metallic-roughness, emissive and occlusion maps, the UV transform, anisotropy, clear coat and
subsurface never reached a browser, a phone, the editor viewport or a transparent surface. `surface.wgsl`
now evaluates a material for the G-buffer and the forward shader alike, the lighting terms for the extra
lobes are shared functions in `pbr_ext.wgsl`, and on the desktop path the forward shader samples
irradiance volumes too. One panel under a bright sky, tilted and head on, per knob and map: at most 0.8
of 255 apart when measured, under 2 asserted.

**The first version took a phone from 62 fps to 20,** an Adreno 618 drawing a cube and a floor, and only
the phone could say so. Measured by taking pieces out: the extra samples cost nothing visible, the
anisotropy, clear coat and subsurface branches took it from 43 to 20 though no material used them, and
the UV transform and tangent basis per fragment from 69 to 44. Both have a right place to go. The UV
transform and the tangent basis are linear, so they are computed per vertex now, on both paths: 64 fps
with every map still read. The three lobes moved to a second set of lit pipelines on the forward-only
path, which batching picks for a material that uses one; `the_plain_web_shader_leaves_the_lobes_out`
holds that in place, since no test without a phone can measure it. **What is left is a real limit:** a
clear coat on a floor filling the screen reads 20 fps on that phone, because that surface really does
pay for all three.

**A night of features took the same phone back down, and tiers put it right, 2026-11-07.** Coat roughness,
reflectance, LOD crossfades, back faces lit as back faces and fog modes each went into `shader.wgsl`
behind a branch nothing in Nişancı takes, and every gate stayed green: 63.7 fps became 53.6 with the phone
upright and the floor filling the screen, twenty readings each in one sitting, and 102 became 89 on its side. The lit shader has three tiers now on the forward-only path. The plain one is
single-sided, opaque and has no discard, and it is what most of a frame is. `DETAILS` adds what a draw has
to ask for: back faces, cut-outs, crossfades, its own reflectance, the blend modes, the debug views.
`LOBES` adds the three lobes. `routing::needs_details` and `SceneState::lit_pipeline` choose, the desktop
path has everything always, and `the_plain_web_shader_leaves_the_lobes_out_and_the_variant_has_them` holds
it in place. `unlit.wgsl` got the same split with `KEEPS`. Which fog and which `FogMode` stopped being
decided per fragment altogether: `frame_uniforms::frame_fog` settles them once a frame for every path,
and `height_fog` is arithmetic. The plain tier reads 63.1 upright and 103 on its side. **What it costs:** a floor that takes
`DETAILS` read 84 where the plain one read about 97 in that sitting, so a cut-out filling the screen pays
for being one. And an opaque material's texel alpha no longer shows through on these paths: with no
discard it would have vanished while still writing depth, so the plain tier draws it solid, as the
G-buffer always has. A surface that shows through says so with `is_transparent` or `alpha_cutoff`.

**Measuring it taught more than the fix.** `Time::fps` is one frame's `1/dt`, so a few readings are noise:
twenty per build is the least that separates them, and only in one sitting, since the same old build read
102 and then 82 an hour later as the phone warmed. Frames counted at SurfaceFlinger are a different
number, because frames that land in one vsync are dropped there. And less code is not always faster on
this driver: an exponential-only fog for the plain tier, with strictly less to do, read 85 against 103
by both counts, for no reason found, which `height_fog` says next to the code. The driver is a black box, so
measure rather than reason. Not measured: a browser.

**Then the environment, which was most of the frame, 2026-11-08.** With the tiers in, the presets and
`Renderer::sky` were still worked out at every fragment, twice, for the light and for the reflection: a
constant in their place took the same phone from 63 fps to about 140. They depend on a direction, a
roughness and what the frame says about the sky and the sun, so on the forward-only path they are drawn
into a cube now (`env_cube`), 128 texels at its sharpest and mip `k` at roughness `k / 5`, only when
what they depend on changes, and the lit shader samples it (`ENV_CUBE`). One function,
`scene_environment` in `common.wgsl`, is what the bake, the desktop's forward shader and the deferred
pass all call. In one sitting, alternating, twenty readings each: 52.9 fps before and 92.9 after, as the
phone warmed through the afternoon; the floor's colour moved by at most 1 of 255. A sun that moves every
frame draws the cube every frame, 36 small passes, which was not measured. The desktop path keeps
working it out per pixel, next to its reflection probes.

An environment map reaches that path the same day, through the same cube. It goes through the
reflection probes' GGX prefilter at its own resolution, is copied into the cube mip for mip, and is drawn
behind the scene from mip 0. For that the cube's mips go down to 4 texels, as a probe's do, so mip `k`
is roughness `k / 5`; the floor's colour moved by 2 to 3 of 255 with it. `capture_reflection_probes`
returns at once on that path now, since nothing there reads a probe: a probe in a web or phone scene drew
the world six times for nothing.

~~**The cube's rough mips are too coarse for the presets' lobes.**~~ **CLOSED 2026-11-11.** A matte
floor (roughness 1) lit by the environment alone read 88.76 on the forward-only path against 66.23 on the
desktop. The presets keep lobes about 20° wide even at a roughness of 1 — Studio Neutral's key light is
`pow(cos, 12)` — and mip 5 was 4 texels a face, 22.5° a texel, so an upward normal read the four texels
round the zenith, 19° towards that light: the zenith texel there read 0.183 where the function is 0.03.
The sky's cube stops at 16 texels now (`env_cube::sky_levels`; 128, 64, 32, 16 — a roughness of 0, ⅓, ⅔
and 1), and the shader takes the roughness across the cube's own mips, so a map's cube, a GGX prefilter
that is as smooth as 4 texels at a roughness of 1, still goes down to 4 as a probe's slot does and copies
in mip for mip. The memory is what it was, and the bake is 24 passes where it was 36. Measured on a
rough floor, matte and metal, under each preset (`a_rough_floor_lit_by_the_environment_reads_alike_on_every_path`,
which pins the desktop's values): within 3.1 of the desktop everywhere, where it was up to 41 off
(Sunset Gold metal 94.96 against 135.95); between them, at roughnesses 0.3 to 0.75, within 3 where it
was up to 40 off. Not measured on a phone; the per-pixel cost is one sample either way. **Found
measuring it:** a mirror floor under Sunset Gold reads 184.6 there against the desktop's 178.6 over the
frame's middle 8×8, before and after; the other presets agree within 0.7. It is that preset's sun disc,
`pow(·, 4096)` at a roughness of 0 — about a degree across — which the cube's sharpest mip, 128 texels a
face, 0.7° a texel, spreads by a pixel: 236 with 71 and 78 beside it, against the desktop's 239, 66 and
72. (That floor saw the disc at the zenith because the scene had no sun; it sees the dark sky there since
2026-11-12, and the spread is wherever a mirror shows the disc.)

**A 256-texel sky cube, measured on the phone 2026-11-12 and not taken.** Looking along a mirror at the
disc (`a_mirror_shows_the_sun_disc_alike_on_every_path`), the row and column through it are within 9 of
the desktop's at 128 and within 3 at 256. On the Adreno 618, Nişancı, 20 HUD readings a run, the two
builds turn about in one sitting: with the sky standing still 158.3 fps at 256 against 156.0 at 128 (58
and 52 readings) — nothing measurable; Android's `Graphics` 19.12 MB against 18.95 (+3.1 MB on paper).
With the sky drawn again every frame (its sun turned each frame, under Sunset Gold's rules) 53.7 against
62.9: **2.7 ms a frame**, four times the texels and a fifth mip. Measured again once the cube was drawn
in one pass (below): 122.7 against 139.9, **1.0 ms a frame**, and 7.7 MB more (the cube 3.1, its atlas
4.6). A disc a pixel softer on a mirror is not worth either to a game whose sky moves, so the cube stays
at 128.

~~**A sun the sky does not have drew the cube again.**~~ **CLOSED 2026-11-12, measured on that phone.**
The cube was keyed on every input the presets take, so a turning sun drew it again every frame under
Studio Neutral and Midnight Neon, which keep lights of their own, and under a set sky, which has none:
Nişancı with its sun turning ran at 62.9 fps against 156 standing still. `EnvInputs::of` keys it on what
`scene_environment` reads now (`env_cube::preset_uses_sun`), and the same build turning its sun reads
146.9 (149.4 and 144.5, 20 readings each, with the old one's 51.0 between them).
`the_presets_left_without_a_sun_draw_none` draws each preset with the sun in two places past the key and
holds the shader to it.

~~**A sky that changes every frame cost a phone 8.4 ms a frame.**~~ **CLOSED 2026-11-12, measured on
that phone.** A day's sun under Sunset Gold or Classic Daylight, or an animated `Renderer::sky`, draws the
cube every frame, and it was drawn a face of a mip a pass: 24 passes. Two runs apart (24 passes and 131 k
texels against 30 and 524 k) put most of the cost on the passes, not the texels — a tiled GPU's cost per
render pass. Now every face of every mip is a tile of one atlas, drawn in one pass and copied into the
cube a tile at a time (`env_bake.wgsl`'s `tile`, `env_cube::Atlas`). Nişancı under Sunset Gold with its
sun turned every frame, 20 HUD readings a run, the two builds in turn over one package: 66.2 and 68.6
fps the old way, 137.3 and 138.6 the new — 14.8 ms a frame against 7.3, where the sky standing still is
about 6.4. The redraw costs 0.85 ms where it cost 8.4. The cube's GPU tests (each face where a cube is
sampled, each mip its roughness, the presets' suns) hold the tiles to their faces; the atlas is 768 × 240
texels, 1.5 MB.

~~**A preset drew a sun the scene does not have, at the zenith.**~~ **CLOSED 2026-11-12.** Sunset Gold
and Classic Daylight place their disc and glow by the scene's sun, and a scene without one passed the
placeholder a missing sun's direction holds, straight down: a sunset's sun stood overhead. Each preset
places its own now when the scene has none (`preset_sun` in `common.wgsl`, fed `sun_direction` with its
presence flag in `w`): Sunset Gold's eight degrees over the horizon, Classic Daylight's at fifty-three,
as Studio Neutral's key and Midnight Neon's signs were always their own. Measured on a white mirror
floor, the brightest pixel near the middle (`a_preset_draws_its_sun_where_the_scene_has_it_or_where_its_own_is`):
no sun, the zenith 63.7 (the disc, 247, before) and the preset's own 246.0; a sun overhead that lights
nothing, the zenith 247.3 and the preset's own 134.0, the horizon's glow without its disc. Both paths.
**This changed the look** of a scene under those two presets without a sun: a rough floor seen from
above reads 80.88 where it read 186.27 (Sunset Gold, matte) and 135.15 where it read 170.73 (Classic
Daylight). SSR's sky fallback calls `scene_environment` now instead of a copy of its branches.

**And reflection probes, the same day.** That path has no group for them, so they are group 0's
bindings 6–8: the captured cube array, a sampler and the uniform that places them, packed by the same
`irradiance::reflection_uniform` the desktop's irradiance group uses. `reflection_probes.wgsl` takes its
binding numbers as defs for that. The lit pipelines are built with `PROBES` only while a scene has a
probe: `SceneState::set_forward_reflections` says when that changes and the frame builds the pipelines
again, so a scene without one pays nothing. `a_mirror_shows_what_a_probe_captured` runs on whichever path
a build draws with: a mirror plate reads the sky without a probe and the magenta wall behind the camera
with one, (156, 158, 160) and (232, 188, 231) on the desktop, (94, 97, 102) and (217, 64, 217) with
`--cfg gizmo_forward_only`, the browser's and a phone's path built for the desktop. **Not yet seen on a
phone:** the one attempt drew no frame of the game and the phone disconnected before its log could be read.

Unlit and baked-lit surfaces do not fill the G-buffer. SSR and SSGI no longer reach through them since
2026-11-11 — both are added after the opaque forward draws, in proportion to how much of the G-buffer's
surface the frame's depth shows (`DeferredState::seen_view`): an opaque unlit panel in front of a polished
red cube on a floor took 12 137 and 18 569 of the 96 591 and 100 681 they move on those pixels — the
cube's reflection, the bounce light of both — and takes none now — and the volumetric march stops at them (it reads where to stop from the
depth). The same day they moved ahead of what blends — glass, transparent surfaces, particles, the
fluid — which now shows them as much as it lets through: a pane 98 % opaque took 5 853 and 14 895 and
takes 24 and 67. A reflection no longer shows what blends, as no screen-space reflection does; glass
refracts a frame that has them. The
motion TAA and motion blur read there was the G-buffer's too, the surface's behind, until the same day: a
pass after the forward one draws each opaque surface drawn forward again, through the G-buffer's vertex
stage, into the velocity's `xy` alone where the forward pass left the depth (`fs_motion`), so an unlit or
baked-lit cube moved 30 cm writes −0.0764 as a deferred one does (0 before), and one behind a still wall
writes nothing. Not water (its waves move its vertices), a mirror or a game's own pipeline. Filling the
G-buffer itself is what baked-lit exists to skip, so that stays its own decision.

**The environment presets moved to the forward shader, 2026-11-06 (decided and applied).** They lived
in the deferred shader alone, so `shader.wgsl` lit everything with a fixed warm hemisphere: a red cube
with no sun read red 182 forward and 104 deferred. Both shaders now call `preset_environment` in
`common.wgsl` and use the same environment BRDF, and on one red cube, under all four presets and a set
sky, with and without a sun, metal included, they are under 8 of 255 apart. This **changed the look**
of every transparent surface, of the editor viewport, and of every browser and Android game, all of
which are drawn by that shader.

**Height fog reaches every material path, same day.** It was the deferred shader's alone, so
`Renderer::fog` did nothing on the web or on a phone, and a glass pane, a baked-lit level, water or a
mirror stood outside the fog around them. `height_fog` is in `common.wgsl` now. `shader.wgsl` has one
fragment entry point per blend mode, because fog means something different under each: alpha and opaque
draws fade to its colour, additive ones fade out, multiplied ones fade to white, and premultiplied ones
do both by their alpha. **Baked-lit surfaces are fogged now**, by the default preset's fog too, which
a game with its own lighting will see at a distance until it sets `Renderer::fog`. Unlit materials stay
outside it on purpose: their contract is the exact colour asked for, and editor furniture relies on it.

Particles, smoke and the fluid surface and its spray joined it the same day, in the way each blends: smoke
replaces what it shows by how much of the view it blocks, spray fades out. GPU physics bodies have the same
fog, but nothing in the workspace turns that system on, so no test draws them, and spray is not exercised
either, since a settled pool classifies as all liquid. `fem_render.wgsl` belongs to the `beamng` demo, with
uniforms of its own, and is not an engine path.

**Adding fog to the water found that it was drawn over the whole frame.** The depth pass and the blur had
come to keep the world normal in xyz and the depth in w, and `fluid_composite.wgsl` still read x as the
depth, so no background pixel counted as empty. It also had no depth of its own to test, so water showed
through anything in front of it. It reads w and writes `frag_depth` now, and takes the real normal and view
vector instead of screen-space stand-ins, so **the fluid looks different**: `fluid`, `fluid_rigid` and
`ocean_scene` were not looked at afterwards, because they open a window. The test uses a pool of 10 000 in one
renderer: a new renderer per frame with the default 100 000 particles reset this machine's GPU ring eight times.

A material of the game's own is drawn deferred since 2026-11-11: see the head of this entry.

### A4. Extrusion / 2D-shape-to-mesh machinery — **landed 2026-08-24**

Measured in `3d_shapes`: of the 26 meshes that demo wants, **6** had a ready-made constructor in
`AssetManager`, and **15 of the remaining 20 came from this single gap** (8 extrusions + 7 ring
extrusions). The other five are individually missing: tetrahedron, conical frustum, icosphere,
3D segment, polyline — and they still are.

`asset::primitives::extrude` is the machine. Two entry points, because a prism, a pentagonal prism,
a rounded slab and a torus of square section are not four features but four **outlines**:

- `AssetManager::create_extrusion(outline, depth)` — a closed 2-D outline along Z: two caps and one
  quad per edge.
- `AssetManager::create_sweep(profile, radius, segments)` — the same outline carried around the Y
  axis. A circular profile is a torus, a rectangle a square-section ring.

Outlines live in `extrude::outline` — `circle` (and `circle(r, 5)` *is* the pentagon; there is no
separate regular-polygon builder because there is no separate shape), `ellipse`, `rectangle`,
`stadium`, `star`. A new shape is a function returning `Vec<Vec2>`, not another `create_*`.

**The caps are the half with a decision in it.** Walls are one quad per edge. Caps need the outline
triangulated, and a **fan** — the obvious answer, and what the demo's own hand-rolled pentagon
used — is correct only for a *convex* outline; a star, an L or an arrow fanned from one vertex puts
triangles outside the shape. `triangulate` is ear clipping, so concave outlines come out right.
Tested by **area**, not by triangle count: a wrong triangulation still returns `n − 2` triangles,
and the shoelace sum is what notices that they do not cover the outline. A self-intersecting
outline is refused rather than approximated, and the loop that refuses it is bounded — an ear
clipper with no ear available otherwise spins forever inside a mesh builder.

What it does not do: holes (an annulus is a sweep here, not an extrusion), bevels, self-intersecting
outlines, or smooth normals — every face is flat, matching `create_cube` and the rest of the
directory.

### A5. Reflection probes — **up to four, box parallax, blended — CLOSED 2026-11-01**

Measured in `pbr`: a metallic surface has no environment to reflect. SSR covers what is on
screen (`ssr` measures it working well) and nothing else.

**`ReflectionProbe` (component) + `gizmo_renderer::reflection`.** The game path renders the scene
from the probe's position six times — 90°, square, stopped at the HDR target — copies each into a
`Rgba16Float` cube, and prefilters the mips by roughness (GGX, filtered importance sampling). The
deferred lighting pass's specular term then reads `cube(R, roughness × max_mip)` instead of the
procedural sky (group 3, bindings 2–4, alongside the irradiance volume). Captured on the first frame
and again after `request_capture()`; each face in its own submission; TAA, SSGI and motion-blur
history set aside during it. With no probe the term reads the sky exactly as before.

Tested: the cube is the right way round — six axis directions read their wall, and white quarters
on a side wall and on the ceiling land where they are (the cube convention is left-handed, so a
right-handed render of each face is copied mirrored; dropping the mirror or flipping the ceiling's
up vector fails it); a mirror in a coloured room reflects the wall behind the camera with the probe
(1 200+ of 1 536 pixels) and the sky without; removing the probe restores the no-probe frame to the
pixel. Five mutations red. `pbr` with `GIZMO_PROBE=1` shows the smooth metals reflecting their
neighbours.

**Box-projected parallax, same day:** `ReflectionProbe::influence` (half-extents of a world-aligned
box around the probe, usually the room). The lighting pass traces each reflected ray from the
surface to the box's far wall and looks the cube up toward that point as seen from the probe.
Measured with a mirror 3 m beside the probe, facing a wall half white on its side: by direction
1 008 magenta / 528 white, with the box 1 536 white / 0 magenta. The scene sits off the world
origin, so forgetting to subtract the probe's position or centre the box on it fails the test;
four mutations red.

**Clear coat and the rough mips, same day.** The clear-coat layer reflects the probe too (at its own
0.08 roughness, through the same parallax lookup): a dark, rough cube's face gains 1.79 of magenta
excess with a coat against 0.16 bare — and 0.17 with the coat still reading the sky. The rough mips
are tested: at the roughest mip the +X wall's saturation and the gap to the −X wall both fall; a
prefilter that only copied mip 0 down keeps them (0.71 against 0.74).

**Several probes, blended, same day.** Up to four, in one cube array (the lighting pass has no bind
group left for more textures). Boxed probes are local: each weighs in only inside its box, fading
in over `blend_distance` from the walls, normalised where boxes overlap; whatever they leave is the
background — the first probe without a box, else the sky. Tested with two closed rooms 30 m apart:
each mirror reflects its own room (only-the-first-probe leaves room B's mirror on the sky,
every-probe-reads-slot-0 gives it room A's magenta). And an edit after the capture —
`blend_distance` 0.5 → 20 — reaches the lighting pass without a recapture: room A's magenta excess
39.17 → 23.14. Before that it did not: parameters went up only with a capture, so `intensity`,
`influence` and `blend_distance` changed nothing until the next one. Positions stay where each slot
was captured. Behaviour change: a single boxed probe now leaves surfaces outside its box to the sky
instead of reflecting itself by direction there.

**Transparent surfaces, same day.** The forward pass — transparent and double-sided lit
materials — read neither the probes nor even the procedural sky: its specular environment was a
hemispheric stand-in. It now reads the probes through the same `probe_environment`, now a shared
shader module (`gizmo::reflection_probes`, at `#{REFLECTION_GROUP}`), with the irradiance volume's
group bound at 5 — the native device's sixth, which nothing used. With no probe it still returns the
stand-in, unchanged (since 2026-11-06 the presets instead, see A3). Measured then: a half-transparent metal cube's magenta excess 0.38 → 4.80 with a
probe, 0.39 with the forward shader ignoring it. Native only: the web's four groups are all spent.

**The studio captures too, same day.** `gizmo-studio` calls the game path's
`capture_reflection_probes` before its own passes, so an editor viewport reflects the same probes a
game does. The game path's draw list now skips `EditorOnly` furniture (a no-op in a game, which has
none); without that the grid and light icons would be baked into every probe the editor captured.
Tested in the studio's own pipeline with green furniture covering the wall a mirror faces: magenta
excess 15.33; −14.12 with the furniture skip removed; 1.63 with the studio not capturing.
`render_parity` dropped both the `ReflectionProbe` and the `EditorOnly` exceptions — each type is
now known to both paths.

Not done for probes: real-time recapture (a probe is a level-load cost), probes on the web.

### A5b. Split screen / multi-viewport — **CLOSED 2026-11-01**

**`Camera::viewport` + `Camera::order`, drawn by `render_viewports`** — which `default_render_pass`
calls by itself as soon as any camera has a viewport, so every host that already renders a scene
gets it. Each camera with a viewport draws into its own rectangle (fractions of the target, top-left
origin; `Viewport::{left_half, right_half, top_half, bottom_half, quarter, FULL, new}`), lower
`order` first, and the HUD is drawn once over the whole target. Demo: `split_screen` (B cycles side
by side, stacked, picture-in-picture, single camera).

What the remaining layer turned out to be — not the one this section predicted. Temporal state was
the expected gap; the larger one was that **the draw path uploads camera-dependent data with
`queue.write_buffer`** beyond the uniforms `SceneView` separated: sprite vertices (built with the
camera's view-projection), the culled instance list, the post-process grade. Those writes order
against submission, so two views in one encoder both draw what the last one wrote. Measured: with
both views in one submission, the left view of `split_screen_draws_each_camera_into_its_own_half`
shows **0** red pixels — it draws with the instance list the right view culled. Separating every
such buffer per view would be a rewrite of the draw path; **one submission per view** fixes all of
them at once and costs a submit per camera. The caller's encoder receives only the HUD.

The rest, each pinned by a test that goes red when it is undone:
- **the region**: the last post pass (composite, or FXAA when on) writes only the view's rectangle
  and loads the rest; without it the last view covers the target;
- **the aspect**: the projection is built for the rectangle; with the target's instead, a face-on
  cube measured **22×44** px in a half;
- **once per frame, not per view**: transforms, materials, animation, GPU physics, fluid, particles
  (`prepare_frame`, `draw_ahead_of_views`) — per view, a sprite animation stepped to the wrong
  frame; the HUD is drawn once (per view it read **241** for half-white over black, against ~188);
- **TAA and SSGI history per view** (`Renderer::with_view_history`): every view but the frame's own
  gets its own, **kept by its camera**, swapped in for its draw. TAA's neighbourhood clamp hides most
  of the cross-blending a shared history causes (the left half's red count 2067 → 1933), so the test
  pins the cause: view 0's TAA steps once per frame (shared, it stepped 8 times in 4 frames). Until
  2026-11-10 a history was a numbered slot, the texture cameras' after the split's own views, so one
  more split view moved every texture camera onto another camera's history, and a slot was never let
  go; now a history is its camera's and goes with it (`Renderer::retain_view_histories`, at the start
  of every frame). `a_view_keeps_its_cameras_temporal_state_whatever_views_the_frame_has`: a texture
  camera draws the same picture after three split-screen frames as after three plain ones (1 478
  pixels differed with one shared history).

Not covered: the studio's viewport and Game panel draw one camera (render_parity lists `Viewport`
as game-only, with the reason); the scene is rendered at the renderer's full internal size per view,
so a four-way split costs four full renders.

**A camera that draws into a texture — 2026-11-10.** `CameraTarget` on an entity with a `Camera`:
every frame draws that camera into the texture before its own view (`draw_ahead_of_views`), through
the game path's whole pipeline at the texture's aspect, with a temporal history of its own, each
in a submission of its own — the draw's uploads order against submission, so recorded into the
frame's encoder it would have been the frame's view — and never as the frame's camera
(`active_camera` passes it over) nor as a split-screen view. The studio calls the same function, so a
monitor in a scene shows in the editor what it shows in the game. The texture is made in the
renderer's output format (`GpuContext::output_format`), so it comes out graded and tone-mapped, and
can be sampled and copied out; the render world copies the component. Tested by
`frame_split_tests::a_camera_with_a_target_draws_into_it_and_leaves_the_frame_alone`: the target
holds that camera's picture to the pixel (the same camera drawn as the frame's own into a texture of
the same size); the frame's own view is unchanged by it, drawn from the game world or from a render
world's copy; a portrait target keeps a cube square; and with no camera marked primary, a target
camera first in the world is still not the frame's. `render_to_texture` draws its top camera this
way and writes it out from a pass; it used to flip `primary` between two `default_render_pass` calls
in a raw hook, preparing the frame twice, and is what the history below records. Its mirrors are its own:
each view's are captured for its camera just before it (`begin_view` per view, the frame's own last),
so a texture camera standing apart from the frame's draws its own reflection
(`a_mirror_a_texture_camera_sees_reflects_for_that_camera`: to the pixel what it draws as the frame's
own camera; 13 084 pixels differed with the frame's camera's capture) — and split screen, which
captured none and drew mirrors plain, does the same now. Found writing it, and fixed the same day: a texture camera and a
mirror's capture are submitted before the frame's own encoder, and the frame's GPU simulations
(particles, fluid, GPU physics) were recorded into that encoder, so both drew them one step behind
the frame's view. The simulations are stepped in a submission of their own ahead of every view now,
on both paths (`a_texture_camera_where_the_frames_camera_stands_draws_the_frames_picture`: a texture
camera standing where the frame's camera stands draws the frame's picture to the pixel, a sheet of
fast particles included — 3 368 pixels differed before).

**Everything before the frame's own view is one function, the same in every host** — 2026-11-10:
`draw_ahead_of_views` captures the reflection probes, starts the frame (mirror captures, the histories
of cameras that are gone), steps the GPU simulations once for every view and draws every texture
camera. The editor had its own version of the last two and it had drifted: it stepped its particles
and GPU bodies after its monitors, which drew them a step behind; it drew its monitors at full detail
with `fluid_enabled` never read, so a scene that had not turned the fluid on showed its unstepped
particles on every monitor; it dispatched and drew the whole particle ring with nothing alive; and it
never asked for the GPU bodies' readback. How much of each simulation a frame runs is a
`SimulationDetail` — the game's distance-scaled `NearestOf`, the editor's `Full` — and the share the
step ran is written to the system (`GpuParticleSystem::active_particles`,
`GpuFluidSystem::active_particles`), which is what every view then draws: a draw can no longer pick a
count of its own. `a_view_draws_what_the_frames_step_simulated` holds it at full detail (the monitor
drew the fluid's particles where they start when the draw counted for itself), and
`render_parity` holds the editor to the shared function and to no GPU step of its own.

**The GPU bodies step on the game's clock — 2026-11-10.** `GpuPhysicsSystem` stepped once for every
frame drawn, with a step fixed at 0.016 s: twice as fast at 120 Hz as at 60, still falling under ⏸, and
deaf to a time scale. It keeps a `PhysicsTime` of its own now, and `advance` turns the game's time into
whole steps of its step (`update_params`'s `dt`, 1/60 s by default) — none while paused, the rest of a
short frame carried, at most eight in a frame as on the CPU. Found beside it, in the parameters the solver
reads, and fixed with it: they are written from what the system holds (step, gravity, live colliders and
joints) in one place, so a joint reaches the solver when it is added — it waited for the game's next
`update_params` — and the solver checks the live static colliders instead of all hundred slots, ninety-seven
of them empty boxes at the origin. And a plane collider is uploaded once: it took the next slot of a counter
shared by the whole process every frame, never marked as uploaded, and filled the table with copies of
itself in ninety-seven frames, after which every frame logged an error; the slot is the table's to give
(`add_collider`) and the entity keeps it. `the_gpu_bodies_step_on_the_games_clock` holds all of it (with
the old stepping a frame of 1/30 s was one step; with the old upload the plane was nine colliders after six
frames).

**A GPU body has a way in and a way out — 2026-11-10.** The table starts empty. It started with every
one of its 50 000 slots live — a field of one-kilo cubes falling from 30 m — and three static colliders
(a ground plane, an 80 × 20 × 80 m platform round the origin, a wall): the `1_milyon_kup` demo's scene,
simulated and drawn in every game that turned GPU bodies on (`kumas` hung its cloth inside the falling
field). The two demos that want it put it in (`demo::gpu_box_field`). A slot is the table's to give
(`add_box`, `add_boxes`, `add_collider`, each with an owner) and to take back (`remove_box`,
`remove_collider`, and `retain_owned_*`, which the engine's submit path runs every frame for entities
that are gone or no longer linked). A body's slot used to be the count of linked bodies, so the third body
in, after the first had gone, was handed the second's slot, and nothing ever took a body out. A body taken
out is `BOX_LEAVING` for one step — gone to every pass — in which it wakes the sleeping bodies round it and
forgets its contacts, and only then is its slot given out again; a table emptied from the top gives that
room back. A link the table does not back (copied onto another entity, loaded with a scene) is dropped and
the entity uploaded again, and a readback copied before a body was put in is not read back into it (it
put a new body at the origin, or where the slot's last body was, for a frame).

Found testing it, all in the solver, all fixed with it:
- **The static colliders never worked.** `StaticCollider` padded its type with a `vec3<u32>`, which WGSL
  aligns to 16 bytes: the shader saw a 64-byte collider with its shape at byte 32 where Rust uploads 48
  bytes with the shape at 16, so a plane's normal came out (0, 0, 0) and bodies fell through it. The GPU
  bodies' five structs are in `shader_contract` now (`every_gpu_body_declaration_matches_the_bytes_rust_uploads`).
- **A massless box — immovable, by `GpuBox::mass` — fell.** Gravity was added to every awake box, and the
  push out of a contact was shared by mass, which made a massless body the lightest of all: a floor sank
  under what landed on it, and `kumas`'s pins (massless) never held its cloth.
- **A body on the ground never slept.** Each step's gravity, bounced back at the restitution, kept it
  hopping a few centimetres a second, above the energy it must fall under to sleep. A body meeting a static
  collider slower than `RESTITUTION_THRESHOLD` (0.5 m/s) rests.
- **A contact pulled.** Its accumulated impulse was carried from step to step and never applied as a warm
  start, so it grew by the weight it held every step and the solve's clamp — all that keeps a contact from
  pulling — never bit: a box that had rested a second on the floor could not be thrown up off it (it did
  not move), friction scaled by it held bodies from sliding apart, and a box thrown off a two-box stack
  pulled the lower one 0.3 m up after it. The impulse is the step's own now, from nothing.

Tests: `a_gpu_body_leaves_with_its_entity_and_its_slot_is_nobody_elses`,
`a_gpu_body_rests_on_the_ground_the_game_gave_it`, `a_body_taken_out_wakes_the_sleeping_bodies_round_it`,
`a_body_put_in_is_not_moved_by_a_readback_copied_before_it`, `a_body_in_a_left_slot_starts_with_none_of_its_contacts`,
`a_contact_pushes_and_never_pulls`.

**A heap of GPU bodies falls asleep — 2026-11-10.** A body resting on another body never slept, so a heap
was simulated in full for as long as it lay there. The step added gravity *after* the contacts were
solved: a resting body came out of the solve moving up at the Baumgarte bias — the speed that would cancel
the gravity still to come — sat a couple of centimetres deep in its support, and showed a sleeping
neighbour, which has no such speed, a jolt each time one fell asleep. Gravity is a pass of its own now
(`apply_forces`), before anything is solved, as semi-implicit Euler has it, and a resting body leaves the
solve still. Found on the way and fixed with it: the Baumgarte bias was subtracted from the contact
impulse, so the deeper two bodies sank into each other the less they were pushed apart; only a moving body
wakes a sleeping one it touches
(two resting bodies took turns waking each other, so neither slept); and a massless body counts as at rest,
so a floor does not wake what sleeps on it — a body the game writes in comes with a count of 0 and wakes
its neighbours for one step. `a_box_resting_on_a_box_falls_asleep`: a two-box stack on a floor asleep
within eight seconds, 8 mm deep in its supports (it sank 2 cm before). And
`a_body_taken_out_wakes_the_sleeping_bodies_round_it` is the case it was written for: the lower box of a
sleeping stack taken out, the upper one falls to the floor.

**A raised ground plane stands where it says — 2026-11-11.** A plane is `dot(x, normal) == distance`
(`PlaneShape`); the GPU solver read `dot(x, normal) + distance == 0`, so a ground at y = 2 stood at y = −2
(`a_gpu_ground_plane_stands_where_its_distance_says`: the box rested at −1.7). A ground at y = 0 — every
plane the demos use — reads the same either way, which is how it went unseen.

**GPU bodies bounce off each other — 2026-11-11.** They did not: a box dropped 2 m onto a massless box
came to a stop 5 cm above it and crept down, with no rebound at the restitution of 0.4. The solve applied the
restitution to the relative velocity of the moment in every iteration, so the iterations took the bounce back
out; and a contact the swept test found ahead of time was written as a touching one and its approach stopped
outright. The contact keeps two things more now (`GpuBoxContacts::approach`, 384 bytes a manifold): the
closing speed at the step's start, and — for a contact not yet touching — the gap, as a negative depth, which
the solve lets the two close this step and no more. The bounce is a pass of its own after the solve
(`apply_restitution`), as Box2D does it: once per contact that closed faster than `RESTITUTION_THRESHOLD` and
did push, from that starting speed. `gpu_bodies_bounce_off_each_other`: the 2 m drop rebounds 0.29 m (e²·2 m
is 0.32; the rest is damping). `a_gpu_body_comes_all_the_way_up_to_what_it_meets`: with no gravity, a box
drifting into a wall too slowly to bounce ends up touching it — it hung 1.8 mm short before. The price is
Box2D's: a fast body bounces off a contact found a step ahead, so it turns up to its step's travel short of the
surface (the 2 m drop turned 5 cm above the floor).

**The editor draws GPU bodies — 2026-11-11.** Its viewport and Game panel drew GPU bodies from the count a
culling pass leaves and ran none of their own, so in an editor that had drawn no other view no GPU body ever
showed (nothing in the editor turns them on, which is how it stayed unseen). Each culls against its own camera
now, as each view of the game path does (`a_gpu_body_shows_in_the_editor_viewport`: 0 pixels without it). The
Game panel draws the particles and the fluid's surface too: it left them out because the frame's particle step
was recorded after it, and the step runs ahead of every view now.

**History of this section, kept for the measurements:**

`Camera` has no viewport rectangle, and the render path picks exactly one camera:
`cameras.iter().find(|(_, c)| c.primary).or_else(|| cameras.iter().next())` is the whole of
`active_camera`. Measured in `split_screen` and, more completely, in `render_to_texture`, which
found **three separate obstacles** between here and a second camera:

1. **`default_render_pass` takes no camera argument.** Selection is `active_camera`, so the
   `primary` flag has to be flipped between calls. This part works — measured `Some(5)` then
   `Some(4)`.
2. ~~**`with_simple_scene` stamps one pose onto every camera.**~~ **CLOSED 2026-08-23** (D7) —
   found by this demo and fixed in the engine. The second camera, spawned at `(0, 7.0, 0.2)` with
   pitch −1.15, used to read back as `yaw −1.57 pitch −0.21 T(0, 1.4, 6.5)` at draw time.
3. ~~**There is one `global_uniform_buffer`, written with `queue.write_buffer`.**~~ **CLOSED
   2026-08-23** — as `SceneView`. Those writes order against *submission*, not against encoder
   recording, so two passes recorded into one encoder both read the **last** camera written; this
   was the deepest of the three and was invisible until the first two were worked around. A
   `SceneView` owns its own uniform buffer and group-0 bind group, `SceneState` gained
   `views` + `active_view`, and every pass now binds through `view_bind_group()` and writes through
   `view_uniform_buffer()`. Two views, one encoder, one submit.

One remains — flipping `primary` between calls — and the encoder-per-camera workaround is gone.
Measured on the off-screen target's three brightness bands: the trap gives `54.42 / 139.18 / 84.39`,
per-camera-submit gives `88.80 / 101.40 / 63.07`, and `SceneView` in one encoder gives
`89.70 / 99.02 / 86.14`.

**The third band was a real remainder, measured rather than reasoned about — and closed
2026-08-24.** Replacing the sun with a shadowless `Generic` light made the two agree to within 1.5
on all three bands, so the whole difference was the shadow cascades: *derived* from the camera into
`shadow_cascade_uniform_buffers`, and shared, along with the cluster table `upload_clusters` fills.
Obstacle 3 again, one level down. Both now live on `SceneView`, reached through
`view_shadow_cascade_buffer`, `view_point_shadow_buffer` and their bind-group pairs, and the lower
band reads **62.82** against per-camera-submit's 63.07.

**The shadow textures did not need copying**, which is the measurement that kept this cheap: render
passes execute in recording order, so each view's shadow pass redraws the same cascade array
immediately before that view's main pass samples it. Only the uniforms could not be shared, because
`queue.write_buffer` orders against submission. A second view costs about **460 KB**, not the
144 MB a second 3072²×4 cascade array would.

`two_cameras_in_one_encoder_render_two_different_frames` guards it, and had to be rewritten to do
so. Its original claim — "two passes without a view are pixel-identical" — was measuring the wrong
half: the *second* pass reads the last camera written, so it is right by accident, and the **first**
is the one rendering someone else's camera. It now compares the first pass against that camera
rendered alone: 0 pixels of drift with per-view state, and reverting either separation is visible —
**283 pixels** for the cascades, **2912** for the cluster table.

**Still shared: temporal state.** TAA history and SSGI accumulation are per-renderer, not per-view.
The test disables both, because with them on a single frame carries a 500-pixel noise floor that
buries the camera's own difference. That is the next layer of this same gap.

**Render-to-texture itself works**: `default_render_pass` accepts any `TextureView`.

### A6. No MSAA — **by decision**; CAS sharpening added 2026-11-01

Measured in `anti_aliasing`: every render target in the tree is `sample_count: 1`, and the
deferred G-buffer path is not MSAA-shaped anyway. FXAA and TAA both exist and both measurably work.

**MSAA stays out, deliberately.** On a deferred path it means every G-buffer target multisampled
and lighting run per sample (or edge-detected and run per sample there) — at ×4, four times the
G-buffer memory — to fix the one thing TAA + FXAA already measurably fix: the hardest step falls
191 → 126 with both on. What TAA costs is softness, and that is what was missing.

**TAA keeps a moving picture sharp (2026-12-13).** A strategy game's camera slides over the ground
most of the time, and the resolve was soft exactly then: it un-jittered the current frame by a
bilinear read at `uv + jitter` — half a pixel's blend every frame — and read the history bilinearly
between pixels every frame, a blur that added up while the camera moved. Now each pixel of the current
frame is rebuilt from its 3×3 neighbours, each weighed by how far the place its jittered sample holds
is from the pixel's centre (a Gaussian near Blackman-Harris, `exp(−2.29 d²)`, Karis 2014); the history
is read through a five-tap Catmull-Rom; and it is clipped toward the centre of the neighbourhood's
spread about its mean (variance clipping, γ 1.25, within its least and most) instead of clamped
channel by channel. Measured in `taa_keeps_a_panning_scene_sharp` (a floor tiled in 20 cm squares,
the camera sliding 0.37 px a frame; detail = mean neighbour step, against the same frame without
TAA): sliding **0.674 → 0.761**, still 0.819 → 0.809 — the old resolve fails the new test's 0.72.
In `anti_aliasing` (frame 240, still camera, 948 × 492, HUD panel left out): mean |grad| 5.62 → 5.53,
hardest step **137 → 131** (175 without TAA). A narrower kernel (`exp(−3.2 d²)`) kept 0.781 sliding
but gave the hardest step back (138) and shimmered a little more on a still scene (12 pixels a frame
of 315 edge pixels against 10), so the standard width stays. Every TAA golden test holds: the moving
cube's trail 52 → 49 pixels, a still scene's shimmer 9 → 10 of 315, the small lights, the frame's
edge.

**Temporal upscaling — TAAU (2026-12-13).** A scene drawn below the size it is shown at
(`Renderer::set_render_scale`, dynamic resolution) was its small frame stretched over the view. With
TAA on, it is now put together at the shown size (`Renderer::set_temporal_upscaling`, on by default):
the view's history is kept at the size it is shown at (`with_view_shown_at`), the jitter comes round
over more frames as each scene pixel covers more output pixels (eight times the cover, at most 32),
and each output pixel takes this frame's samples by their distance in *output* pixels, its share of
the blend weighed by how near the nearest one is (sample confidence, Karis 2014), so a pixel no
sample lands near this frame keeps its history. The clip box follows the output pixel: the least and
most from the four samples round it, the mean and spread weighed by distance — made from the whole
3×3 of the scene pixel, it was the same for each 2 × 2 block of a half-size scene, and blocks showed
where the clip bit. The composite reads TAA's output instead of the HDR target, which the blit fills
with it read down to the scene's size for bloom and exposure; FXAA and SMAA do not run over it (their
targets are at the scene's size and TAA has done their work), CAS does, at the shown size. Debug lines,
world sprites and world text, drawn into the HDR target after the resolve, are drawn before it while it
upscales, so it carries them up. Measured in `taau_puts_a_scaled_scene_together_at_the_size_it_is_shown`
(the 20 cm floor in 128 × 128, drawn at 64 × 64, against the frame drawn at 128 × 128 without TAA):
still, detail 21.2 stretched → **42.7** (54.4 at full size), mean difference from the full-size
frame 41.5 → **16.4**; sliding, 18.5 → 39.3 and 44.8 → 21.9. Two faults the first measurements found:
a size check in the view's draw made the history again at the scene's size every frame, so it kept
none (no better than stretched: 26.1, 40.8); and the box per scene pixel (37.2, 26.3). In
`anti_aliasing` (`GIZMO_AA=taau` and `half`, frame 240, 948 × 492): mean |grad| 3.93 stretched,
**4.72** upscaled, 5.54 with TAA at full size. A pattern finer than the scene's pixels near the
horizon shows a faint moiré under TAAU, as it does stretched.

**Frame generation (2026-12-13).** A frame the GPU did not draw: after each drawn frame the app
presents a second one, the drawn frame moved on by half of what moved in it, with the interface drawn
over it sharp (`Renderer::set_frame_generation`, `gizmo_renderer::frame_generation`). It is
extrapolated, not interpolated — the frame *ahead* of the last one, not the one between the last two —
so it adds no latency; what the last frame cannot know (the far side of something turning, what a
moving thing uncovers) is wrong for half a frame. Each output pixel finds where it came from by going
back along the motion three times (`q = uv − ½·motion(q)`): the G-buffer's velocity where there is
geometry, the camera's reprojection on the sky. The post chain's output is copied before the
interface (debug overlay, egui) is drawn, so the interface is drawn again over the generated frame
and does not smear. Needs the deferred path, one view filling the frame (a split screen keeps
nothing), a surface the frame can be copied from in its own format, and a present that waits for the
display — without vsync the generated frame would follow the drawn one at once and never be seen, so
none is made. Under vsync the drawn frames then come at most at half the display's rate: for a game
that cannot reach it, not one that can. Measured in `a_generated_frame_is_the_scene_half_a_frame_on`
(a camera panning 10 cm a frame over a floor of 20 cm squares, a cube crossing the other way, 128 ×
128): distance from the scene drawn half a frame on, the last frame shown again **29.8**, the
generated frame **6.85**; at a tenth of that motion the two were even (8.0, 8.2), the bilinear read
softening a pixel-wide pattern as much as the move gains. In `kare_uretimi` on a 144 Hz display:
73 frames drawn a second, ~146 shown; 144 drawn with it off.

**Frame generation between two frames (2026-12-13).** `set_frame_generation(Some(Mode::Between))`:
the frame between the one before and the drawn one is shown in the drawn one's place, and the drawn
one after it — a refresh later than ahead, and truer. Each drawn frame keeps its motion and depth in
textures of its own (`fs_pack`: the G-buffer's are written over by the next draw), two frames deep.
A pixel of the frame between has two places that may hold it: in the drawn frame, the point whose
motion brought it through here; in the frame before, the point its own motion, carried on, takes
through here. Each is kept only if it does lead here (within a pixel and a half); of two, the nearer
is in front, and two at one depth are blended — so what a moving thing uncovers comes from the frame
that shows it. Measured in `a_generated_frame_is_the_scene_half_a_frame_on`: the scene half-way from
the 23rd frame to the 24th is 30.0 from the 23rd, **5.81** from the frame put between (ahead, 6.85
from the scene half a frame on); the frame shown after it is the drawn one, unchanged. In
`kare_uretimi` (`GIZMO_FG=ara`, G cycles off / ahead / between): 31 drawn a second, ~62 shown on that
run's display. A one- or two-pixel notch shows where a near post passes in front of a far one. Still
absent: a learned or optical-flow motion for what the G-buffer does not move (shadows, reflections,
particles go with the surface under them), and generation on the forward path.

**CAS — contrast-adaptive sharpening — is now the last post pass** (`gizmo-renderer::cas`,
`renderer.cas`, off by default, `set_sharpness(0..=1)`). Composite → FXAA → CAS → output, so it
sharpens the final image, writes a split-screen view's rectangle, and the HUD is drawn after it.
Measured in `anti_aliasing` (frame 240): TAA + CAS raises the mean gradient TAA lowered (2.60 →
3.24, above the 2.90 of no AA at all) and gives back part of the hardest step (145 → 184) — detail
and stair-stepping are the two ends of one axis, and sharpness picks the point. Tests: a soft edge
is steepened and a flat area left alone, sharpness reaches the shader (each of three shader
mutations red); in a frame, CAS present but disabled changes **0** pixels, enabled it raises the
edge sum 36 830 → 95 540 at sharpness 1; with CAS on, split screen still writes only each view's
rectangle.

**FXAA quality presets, same day:** `FxaaQuality::{Low, Medium, High, Ultra}` through
`FxaaState::set_quality` — the classic presets' contrast thresholds and search lengths; `High`, the
default, is exactly the previous pass. Over stripes of rising edge contrast: 396 / 564 / 672 pixels
changed at Low / High / Ultra.

**SMAA 1x since 2026-11-08** (`crate::smaa`, `Renderer::set_smaa(Some(SmaaQuality::High))`): edges,
blending weights and neighbourhood blending, Bevy's WGSL port of the reference, with the reference's own
area and search tables shipped as `smaa/*.bin` under its MIT licence. It takes FXAA's place in the chain,
edge detection reads the frame display-encoded as SMAA's thresholds expect and the blend reads it as light,
and it is built only when asked for. A shallow staircase takes in-between values at every preset while the
rows far from it and a vertical edge on the pixel grid are left exactly as they were, which a blur cannot
do; in a frame, a turned black cube against the sky has 0 in-between pixels without a filter and 112 with
SMAA, and FXAA on as well changes nothing, since the chain runs one or the other. Not measured on a phone.

### A7. Area lights, light cookies, contact and soft shadows — **CLOSED 2026-11-02**

Sphere, tube and rectangle lights exist, spot lights project cookies, the sun has soft and contact
shadows, and since 2026-11-11 every local light casts when it asks to, as soft as its source is
large. The `area_lights` demo shows all of it. What is left is narrower than the heading ever was: no
cube cookies for point lights, and no cookies on web. Each item:

- ~~**Local lights barely cast.**~~ **CLOSED 2026-11-11.** The sun cast through its cascades and one
  point light — the first in rank — through a cube map while `Renderer::point_shadows_enabled` was set,
  looked up by the deferred pass alone, so nothing drawn forward (glass, the editor's viewport) saw
  it; spot and rectangle lights cast nothing, and a spot in a room lit the floor behind a pillar.
  Every local light now says for itself whether it casts (`PointLight`/`SpotLight`/`RectLight::
  casts_shadows`, `with_shadows()`, off by default; the renderer-wide flag is gone), and the ones that
  do share one depth texture array (`gizmo_renderer::local_shadows`): a spot whose cone is no wider
  than 80° (Unreal's cap) takes one layer down it, a point or rectangle light — or a wider spot — six,
  a cube around it, the face picked in the shader by the direction from the light. The layers go to
  the lights in the frame's rank order until 32 are spent; the array grows to what a frame asks for
  (4 MiB a layer at 1024²) and does not shrink. The CPU builds each layer's matrix, the shadow pass
  draws through it, and both lit shaders look it up through it — `local_shadow_visibility` in
  `common.wgsl`, 3×3 filtered, with the cascades' two biases — so the three cannot disagree about a
  face; each layer reaches four texels past its share so a filter at a face's edge reads the scene.
  Off-screen casters are kept for any layer's frustum as well as the cascades', and the editor draws
  the layers as the game does. Measured over a floor, a cube under a light 3.5 m up: a point, a 40° and
  a 69° spot (one layer), an 83° spot (six) and a rectangle light cast 576, 576, 578, 576 and 576
  shadow pixels, none of them a pixel without asking. Put 30 m off along a sun leaning on both axes —
  the spot aimed past the cube, so it sits off the middle of every layer — each casts onto the sun's
  252 pixels: point and rectangle 249 of 263 (94 %), the spot 251 of 279 (90 %). A point light 1 m up
  casts all four ways through its side faces (1 421, 1 421, 1 392, 1 422); a cube 4 m off screen and
  outside the cascades casts 12 025 pixels into the frame; a spot and a point light 4 m apart cast 825
  and 577; an open floor 17°, 52° and 72° off a spot's or a point's axis does not shadow itself by a
  single level. In the viewport, a point, a spot and a point-sized rectangle light cast alike (886, 877, 880), and
  nothing without asking (`a_local_light_casts_in_the_viewport`). With a normal map tilting that floor
  1.2 rad toward the light, at most 3 levels of 255 remain — 10 without the depth bias, which is what
  it is for (the normal offset alone clears any flat surface); both biases read the shading normal, as
  the cascades' do. Broken on purpose, each of these is caught: off-screen casters kept for the cascades only, a
  layer read mirrored, the ±X or ±Z faces swapped, the lookup ignored, the normal offset or the depth
  bias removed. The one point light that could cast before cast this cube's shadow at 762 pixels (and
  the plane's at 431), through a cube map and the hardware's cube lookup; nothing had measured it
  against anything. On the web and a phone since 2026-11-13, read with one tap at 512² (below). The `spotlight` demo's sixteen
  cones cast now — its documentation said they did — and the `lighting`
  demo's lamps and spot. **Each pass draws only the casters in its frustum since the same day**
  (`gizmo_renderer::shadow_culling`): a batch's instances are in spatial order, cut into runs of 64
  with a box each, and every cascade and layer draws the runs it meets. Measured on 2 500 objects
  (3.8 million triangles) under 16 shadowed spots: 26 096 shadow instances and 15.3 ms a frame →
  5 698 and 10.7 ms (9.1 ms with no shadows); with the sun too, 50 020 and 23.0 ms → 13 607 and
  14.1 ms; every frame byte for byte the unculled one. A spot over one cube of a field of 400 draws 10
  of the 401 casters. **Soft by the source's size since the same day**, as the sun's angular radius
  softens the sun's: the lookup finds the blockers between a surface and the light and filters the
  edge as wide as the penumbra a disc of the source's radius throws past them (`light_source_radius`:
  a sphere's or a spot's `source_radius`, a rectangle's half extents' geometric mean, a tube's
  thickness and half length averaged). Two things it needed. The layers draw every caster by both
  faces: a cube's back faces, which the cascades drew too until the sun's soft shadow was mended the
  same day (A7 below), put its blocking depth at its far side, and its shadow came out a third as soft
  as its light throws (penumbra 182 pixels against 308). And each tap
  is compared against the receiver's own plane there (Isidoro's receiver-plane bias), taken from the
  pixel's screen-space neighbours, not its normal: a filter dozens of texels wide shadowed a slanted
  floor with itself, and one following a normal map's tilt shadowed 13 105 pixels of it. Measured, a
  cube under a light 3.5 m up: a point source's shadow is 439 pixels of umbra and 134 of penumbra, a
  30 cm sphere's 283 and 308, a 60 cm panel's 279 and 311; the sphere's penumbra share is 0.41 over a
  cube just above the floor and 0.73 over one 1.6 m higher. No floor — flat, or normal-mapped 0.9 rad
  and 1.2 rad off — shadows itself by more than 2 (or 3) levels under any of them up to 72° off, nor
  does a drawn cube lit from any side. **The air takes it too since the same day**: the volumetric
  march gave every local light a bulb's sphere of glow and asked no light's shadow, so a lamp behind a
  wall lit the air in front of it, and a spot the air beside and behind its cone, its cookie no part
  of its shaft. Each light reaches the air now as it reaches a surface there — a spot's cone
  (`spot_cone`, one function where the deferred and forward passes had a copy each) and cookie, and
  past its shadow (`local_shadow_in_air`: one bilinear comparison, no normal and no receiver plane in
  the air). Measured on the march's own target: the air in front of a 10 cm wall, a casting lamp a
  metre behind it, 703.9 without the shadow and 1.18 with it (769.3 either way before); beside a
  0.15 rad spot's cone, 0 (211.2 and 211.7 either side, against 259.8 in it); a
  casting slab over one side of a wide cone, 0 on that side and the uncast 26.6 on the other; a
  black-and-white cookie, 26.5 / 0.06. The march's samples were each stepped before they were taken,
  so the last landed up to a step past the surface its ray ends on — through that wall, into the
  lamp's air (71.5 of 769): they end short of it now. Caught when broken: the shadow, the cone or the
  cookie left out, the samples stepped first again. **And the air behind a surface that blends, the
  same day.** Such a surface writes neither the G-buffer nor depth, so the march ran on through it and
  its air was added over everything: a 99 % opaque floor a metre under a lamp read 229.55 against the
  opaque floor's 228.45 — the air under the floor showed through it. Added ahead of what blends, as SSR
  and SSGI now are, the air in front of a pane would be dimmed as much as the air behind. So the
  nearest surface that blends is drawn alone, depth only, ahead of them (through the shadow pipelines
  from the camera since 2026-11-23 — the G-buffer's prepass until then, which the forward-only path does
  not have — into `VolumetricState::veil_depth_view`; an additive one is left out, as it only adds), and the march
  splits the air there: what is behind it is added ahead of what blends, which shows it as much as it
  lets through, what is in front over everything. The floor reads 227.94. A lamp a metre behind a pane
  the camera faces moves 2 381 984 of the frame through an opaque pane, 3 926 242 through one 98 %
  opaque before and 2 345 837 now; halfway between them, 3 729 351 and 3 720 388. Caught when broken:
  all of the air added over everything, all of it ahead of what blends (2 591). A water surface splits
  the air where its mesh lies, not where its waves are. The GPU particles split it too since the same
  day, where they show at all (`fs_veil` in `particle_render.wgsl`): a wall of smoke a metre in front of
  a lamp leaves 52.10 of its air in front and 86.64 behind, where it was all in front (138.74, added
  over the smoke at full strength); an opaque wall in its place leaves 49.65 in front.

- ~~**A plane cast no shadow.**~~ **CLOSED 2026-11-11.** The shadow pass drew every mesh by its back
  faces — right for a solid, whose lit front then never meets its own depth — and a plane, a card or
  a sheet of cloth has no back faces: a plane over a floor, facing the sun, cast **0** shadow pixels
  against a cube's 236, single- or double-sided, and the same under a point light. A mesh knows now
  whether it closes over a volume (`Mesh::closed`, worked out from its own triangles when it is made:
  every edge met by one running the other way, corners welded by position), and one that does not is
  drawn by both faces (`SceneState::shadow_open_pipeline`) in the sun's cascades, the point light's
  cube and the editor's viewport. The plane casts 185, and 431 under a point light (332 through the
  local shadow array since 2026-11-11, above); its lit face
  shadows none of itself, by so much as 2 of 255, with the sun 17°, 52° or 72° off overhead — the
  receiver's normal offset and slope bias were enough once the plane had a depth to compare with.
  Solids were drawn as before; the sun's cascades draw them by their front faces since the same day
  (A7, the soft-shadow entry below). Nothing had tested the point light's shadows at all, and the first
  figures written here (233, and 554 for the cube, now 762) were measured through a second fault:
  that pass drew without the index buffer, so an indexed mesh cast its deduplicated corners three at
  a time and a plane only its first triangle — fixed the same day
  (`a_point_light_casts_an_indexed_mesh_as_its_triangles`; `an_open_mesh_casts_a_shadow_and_does_not_shadow_itself`,
  `an_open_mesh_casts_a_shadow_in_the_viewport`). The test of closedness found the engine's capsule
  open: its equator ring sat at 0 for both hemispheres, so each one's last band slanted into the tube
  and the tube's rims met nothing, and an odd latitude count left no equator ring at all. It closes
  now.
- ~~**A cut-out cast its whole quad.**~~ **CLOSED 2026-11-11.** The shadow pass had no fragment
  stage, so a fence's gaps, a leaf card's corners and a dissolving surface's holes all stood in its
  shadow. `shadow.wgsl` has a cut-out stage now (`CUT_OUT`, `fs_cut_out`), which asks the material
  where it is, as the G-buffer's prepass does: the engine's cut-outs and LOD crossfades take it
  (`SceneState::shadow_pipeline_for(closed, cuts)`), and every game surface has its own, composed with
  its `material_surface`, since only its own code knows where it cuts — handed the frame's camera and
  clock (`ShadowVsUniform::{camera_position, params}`), so a surface dissolving over time casts what
  is left of it. Every shadow pipeline has the same four groups (light, material, skeleton,
  instances). Measured over a floor: the plane casts 184; a cut-out kept everywhere 184, cut away
  everywhere 0 (184 before); a surface cutting away the half at x < 0 casts 92, and one cutting
  everything 0 (`a_cut_out_casts_the_shadow_of_what_it_keeps`, and the editor's
  `a_cut_out_casts_what_it_keeps_in_the_viewport`). Measuring it turned up two more faults, fixed
  with it: a `ShadowCasting::Only` object was drawn by the forward pass, and the point light's faces
  were drawn without the index buffer (above).
- ~~**An opaque cut-out was blended where it was drawn forward.**~~ **CLOSED 2026-11-11.** The
  desktop's forward lit pipelines, the forward-only path's `DETAILS` and `LOBES` tiers, the opaque
  unlit pipelines and a game surface's opaque set all blended an opaque draw by its alpha while
  writing its depth, so a cut-out's kept texels under 1 — and an opaque material's texture alpha —
  showed what was drawn before them, by the order the batches came out of a hash map. Measured in the
  editor viewport: a plane at alpha 0.8 cut at 0.5 changed 1 577 pixels by up to 34 between identical
  frames, in 3 renders of 6; on the forward-only path a cube so cut differed from itself at alpha 1 by
  5 476 pixels, and an unlit one on the desktop by 3 614. The G-buffer writes those texels solid, so
  the viewport and a phone showed edges the desktop game does not. Every pipeline an opaque draw takes
  is unblended now (`pipelines::OPAQUE`), and a transparent unlit draw blending by alpha has a pipeline
  of its own (`CorePipelines::unlit_blended`). The cube draws the same frame at 0.8 as at 1 on
  both paths and in the viewport, lit, two-sided, unlit and as a game's surface
  (`an_opaque_draw_is_not_blended_on_any_route`, `an_opaque_cut_out_is_drawn_solid_in_the_viewport`).
  **A look that changes:** a cut-out's soft edges in the editor and on a phone are as hard as the
  game's.

- **Spherical area lights: CLOSED 2026-11-01** — `PointLight::source_radius` / `SpotLight::source_radius`
  (metres, 0 = a point, the default), through `compute_sphere_lighting` in `common.wgsl`, both
  draw paths. Specular takes the representative point (the point on the sphere nearest the
  reflected ray), the lobe is widened and renormalised by (α/α')². Measured, a glossy metal floor
  under a lamp 1 m up: the saturated highlight 186 → 464 px as a 0.3 m sphere while the frame's
  mean holds (88.20 → 87.79); without the renormalisation, 829 px and a mean of 98.25 — energy
  added.
- **Tube lights: CLOSED 2026-11-01** — `PointLight::source_length` (metres along the light's local
  +X, 0 = off, the default), with `source_radius` as the capsule's radius, through
  `compute_tube_lighting`. The representative point is the point on the segment nearest the
  reflected ray, then the sphere step around it; the lobe is renormalised by (α/α_line)·(α/α')².
  Measured, a 1.2 m tube against a 0.3 m sphere over the same glossy floor: the highlight's
  width-per-height 0.72 → 3.36 while the frame's mean holds (85.82 → 87.74); without the line
  renormalisation the mean reads 95.38 — energy added; with the axis never uploaded, 0.30.
- **Rectangle lights: CLOSED 2026-11-01** — `RectLight` (`width` × `height` metres in the
  entity's local XY, lighting the side its forward axis, local −Z, faces), light type 3, through
  `compute_rect_lighting`. **Not LTC**, deliberately: LTC needs two fitted 64×64 tables shipped as
  data, and what it buys over this is an exact *specular* lobe. Here diffuse is exact before horizon
  clipping (Lambert's polygon formula: ½·Σ θ_e n̂_e · N over the four edges) and specular takes the
  representative point (the reflected ray's hit on the light's plane, clamped into the rectangle)
  renormalised across each extent. `intensity` is the on-axis intensity (radiance = intensity /
  area), so a small panel face on lights like a point light of the same intensity. One-sided —
  in the surface terms, in the anisotropic and clear-coat terms (the deferred loop zeroes its
  attenuation behind the panel) and in the volumetric pass, which lit the air behind it until the
  test caught it. Measured over a matte floor from straight above: a 5 cm panel 226.71 under it
  against a point light's 228.45; on edge, the half behind it 61.41 against 61.39 unlit; a 1.5 m
  panel 5258 → 6018 pixels over 150 while the spot under it dims (226.71 → 202.64). Over the glossy
  floor, a 1.2 m × 5 cm panel's highlight 0.80 → 4.44 wide per height, the frame's mean 80.89 →
  83.65. Each was confirmed by breaking it: orientation never uploaded, diffuse from the centre,
  the area halved, the volumetric gate removed, the renormalisation removed — all five fail. Shadow
  casters since 2026-11-11, from their centre (above); the volumetric pass still scatters every light
  as a point otherwise (spot cones included, as before).
- ~~**No light texture (cookie/gobo).**~~ **CLOSED 2026-11-02:** `SpotLight::cookie` — a name
  registered with `Renderer::insert_light_cookie`, or on native a path loaded on first use. Eight
  256² layers in one array beside the shadow maps; the outer cone fills the image, its up is world
  up seen down the cone (the packed spot has no roll). Measured with a black-left/white-right
  cookie on a spot aimed straight down: the floor's halves 65.56 / 88.48 against 93.82 / 93.80
  without it and 61.39 unlit; a cookie named but never found reads exactly as none. Caught when
  broken: the image mirrored (88.50 / 65.56), the layer off by one (61.39 both — an empty layer is
  black), the cookie sampled but not applied, and never packed. **Spot only**; point lights have no cube cookie. On the
  web and a phone since 2026-11-13, through group 0 (below).
- ~~**No shadow at all in a browser or on a phone.**~~ **The sun's, since 2026-11-12.** The forward-only path drew no
  shadow map: WebGPU's four bind groups left no room for the shadow group, so its lit pipelines had none and its frame
  planned none. It draws the sun's now, as a phone can afford — **one cascade** over the whole range
  (`csm::CASCADES_DRAWN`, 2048², one layer, 16 MiB, allocated the first frame that draws it) through the same caster
  pipelines, read by its lit and baked-lit shaders at a coordinate worked out **per vertex**, **one tap**
  (`SUN_SHADOW_PER_VERTEX`: `sun_shadow_coord`, `sun_shadow_tap`), through group 0's bindings 9 and 10 (`SUN_SHADOWS`,
  with `SUN_SHADOW_GROUP`/`_BINDING` defs placing them there and in the shadow group on the desktop), built in only while
  a scene has a sun whose cascade a frame draws (`SceneState::set_forward_sun_shadows`). On by default;
  `ShadowSettings::with_forward_only(false)` turns it off there. A game's own surface casts there too (its caster
  pipeline was the desktop's alone), and `ShadowCasting::Only` keeps its shadow there. Measured on the desktop's
  forward-only build (`a_fill_light_lights_as_the_sun_does_without_its_shadow`, both paths): the floor beside a cube under
  the sun 64.23 against 197.98 open, the desktop's 63.15 against 198.08.

  **Why it is drawn so, measured on an Adreno 618** (Nişancı, its floor filling the screen, portrait, 20 HUD readings a
  run, builds in turn): about 104 fps without it and 90 with it. Drawn as the desktop draws it — four cascades, one chosen
  per pixel, filtered 3×3 — it read 39. Taken apart: the cascades cost about 1 ms (81 fps drawn and unread); sampling
  them about 13 ms (40 read and undrawn); a single tap from the four read 63, from a cascade fixed for the frame 72, the
  3×3 filter's code compiled in and not run 64; building the soft shadow's code only for a sun with a size changed nothing
  (39.5 against 39.0). **Found on that phone:** its Vulkan compiler crashed building any lit pipeline with the sun's
  shadow in — `sun_shadow_visibility` handed the cascade's matrix, its own parameter, on to `shadow_grade`; taken apart a
  piece at a time on the phone, it built with that call gone, and does with `shadow_grade` taking the two projected
  points (`no_web_shader_hands_on_a_matrix_parameter`). The back of a double-sided surface is pushed off the other way
  per fragment, in the tier that draws backs (the front's push shadowed a panel's back the sun shone on: 84 against
  194, 194 both now). It covers **40 m** by default there (`SHADOW_DISTANCE`): over 100 m that cascade's texels were
  about 10 cm and a crate's shadow stepped at its edges; over 40 m about 4 cm, and two runs each, in turn, read 100.6 fps
  against 98.9 — it costs nothing (one earlier reading of 73 was the phone in use). Since 2026-11-13 it reaches only as
  deep as the camera sees into what the last frame drew (`ShadowSettings::fit_to_scene`, `csm::seen_depth`), rounded up
  to a half octave: `pinbol`'s table, 4.2 m deep, took 31.5 mm texels over 40 m and takes 4.5 mm over 5.66 m — its
  bumpers' shadows were faint smudges and are whole, for about 0.3 ms on that phone (108.8 fps against 112.0 and 112.8).
  **The local lights' shadows and the spots' cookies since 2026-11-13**, through group 0's bindings 11–13
  (`LOCAL_LIGHT_MAPS`), read with one tap a light (`local_shadow_tap`) from 512² layers, built in only while a frame
  draws a layer or a cookie (`SceneState::set_forward_local_light_maps`). Only there: the desktop's deferred lighting
  layout would hold 17 sampled textures with them, one past WebGPU's 16, and reads them from its shadow group. The
  shadow tests that path skipped run there (its GPU suite 119 where it was 100); five stay the desktop's, measuring a
  light's size softening its shadow (one tap does not) and the deferred pass's contact shadows. On an Adreno 618
  (Nişancı with a casting point light 3 m over its floor, portrait, 20 readings a build in turn): the six 512² layers
  cost nothing that shows (52.6 fps drawn and unread, 52.2 without), the reads about 2.8 ms with the floor filling the
  screen (45.7); a scene without a casting light reads as before (88 against 86.7 and 96.6). **Its lit shaders carry
  only the kinds of local light a scene has since the same day** (`LightShape`): the loop held the rectangle's, tube's
  and sphere's lighting under a plain point light (64 fps against 92 without them), and the loop and its cluster
  lookup ran with no light at all — Nişancı as it is reads 127 where it read 87.
- ~~**No contact shadows.**~~ **CLOSED 2026-11-01; down to a coin since 2026-11-11.**
  `DirectionalLight::contact_shadow_length` (metres, 0 = off, the default). The deferred lighting pass
  marches from each pixel toward the sun in screen space against the depth buffer: pixel by pixel,
  compared where the march enters each pixel and where it leaves it (the first 32 pixels; a march longer
  than that on screen goes on in 16 even strides), with the receiver's own depth run across a pixel as
  its tolerance. Measured on a step under a 15° sun, seen from 1.2 m at about 1.1 cm a pixel: a 2 mm
  step — a coin, its shadow 7.5 mm, under a pixel — darkens 112 pixels, a 5 mm step 224 and a 1 cm step
  336, one column of 111 for each pixel of shadow; the cascades hold none of them at their own bias. A
  3 cm step's shadow is 11.2 cm, about 1 150 pixels: the cascades hold 660 of it at their own bias — its
  first five centimetres, where the floor is within their slope-scaled bias of the step's face, are
  lost — and none at three times it, and contact shadows find 1 122. Open ground changes by not one
  byte: flat, rising 20° and tilted 20° across, seen steeply and grazing from 2 m and 30 cm, under a
  sun 15° and 50° up from three sides. Before, the march read the f16 G-buffer, started a centimetre
  off the surface, wanted a 5 mm gap and stepped a sixteenth of its length at a time, so nothing under
  about 2 cm cast a contact shadow (332 of the 3 cm step's pixels, 0 of a 1 cm step's), though the
  setting's documentation promised a coin until 2026-11-11. Caught when broken: the receiver's depth
  run left out of the tolerance (33 006 bytes of open floor shadowed with itself), the crossings
  replaced by strides, the march pointed away from the sun. **Every light has them since the same
  day**, not the sun only: `PointLight`, `SpotLight` and `RectLight` (and a fill or rim
  `DirectionalLight`) have a `contact_shadow_length`, carried in the light's shadow entry as
  millimetres above its layers (`LocalShadows::with_contact_shadows`), and the lighting pass marches
  toward each light that asks, never past it — whether it casts a map or not. Measured, the 1 cm step
  lit by a point light and by a spot 15° up, casting no map: 448 pixels of contact shadow each, not a
  byte of open floor moved; casting a map too, the map's shadow of a slab hung out of the march's
  reach (5 709 pixels) stays as it is. Caught when broken: the lengths not packed (0), the entry read
  without masking them off its layers (10 753 bytes of open floor). The forward pass has none (it draws
  into the depth buffer the march reads).
- ~~**No percentage-closer soft shadows.**~~ **Corrected and closed 2026-11-01; on every lit path
  since 2026-11-11.** This line described the *forward* path's fixed 3×3 PCF. The deferred path did
  have PCSS — a blocker search and a penumbra estimate — but with the light size a constant (`0.004`)
  and the filter clamped to 0.6–1.2 texels, so every edge came out about one texel wide: PCSS in
  name. Now `DirectionalLight::angular_radius` (radians; 0, the default, is a sun with no size and a
  3×3-texel edge) drives a physical penumbra `d·tan θ` each side, d the gap between the blockers and
  the surface, converted to shadow-map UV through the cascade matrix's row lengths, up to 64 texels
  each side, its 25 taps turned per texel against banding. Measured, a 3 m pillar's 4 m shadow:
  18 / 103 / 236 penumbra pixels at 0 / 0.02 / 0.06 rad — sharp at the base, soft at the tip. The
  first version read the cascade's scale from `m[0][0]` alone, near zero under a tilted sun, and
  softened nothing; the test pins that. **2026-11-11:** one lookup for every lit path
  (`sun_shadow_visibility`, `common.wgsl`). The forward shader — glass, every transparent surface,
  the editor's viewport — and the baked-lit one filtered 3×3 whatever the sun's size; under a 0.05
  rad sun a cube's penumbra is now 406 pixels deferred, 415 forward and 568 baked-lit (164 / 179 / 222
  with no size), and 925 in the editor against 371. The forward shader also ended its shadows in a
  line at the covered range's edge and ignored the normal-offset multiplier, and the baked-lit one
  kept a flat 16 cm depth bias of its own. And the cascades draw a closed mesh by its front faces —
  what the sun meets, which a penumbra is measured from — where they drew its back faces, which put
  a solid's blockers at its far side: a 1.2 m cube and a 5 cm slab with the same top cast the same
  soft edge under a 0.1 rad sun (569 and 544 penumbra pixels; by back faces 288 against 532), and the
  pillar's penumbra above grew from 18 / 91 / 196. Each tap compares against the
  receiver's own plane, as the local lights' do, and the biases keep a lit face off its own depth: no
  floor shadows itself by so much as 2 levels of 255 with the sun 17°, 52° or 72° off overhead, sharp
  or 0.05 rad wide — a slab on any of the three paths, a plane, a plane normal-mapped 0.9 or 1.2 rad
  toward the sun on the two paths that read normal maps — nor does a cube. Without the receiver's
  plane, a floor under a 0.05 rad sun 72° off shadows every pixel of itself.

**A trap worth naming:** `PointLight::radius` is **range**, not source size. Growing it widens and
dims the light rather than softening its shadow — measured scene brightness rising
`136.13 → 139.09 → 143.16` as radius goes `2 → 6 → 20`.

### A7b. Occlusion culling — **landed 2026-11-05, opt-in**

**`Occluder`** on a big opaque entity: what is completely behind it, from the camera, draws nothing.
Each view rasterises the occluders' boxes on the CPU into a 36 864-pixel depth buffer
(`gizmo_renderer::occlusion`), and each object the frustum let through is tested against it. Chosen
over a GPU depth readback because it has no latency (nothing pops in from behind a corner), needs no
readback, and runs the same in the browser and on a phone. It leans one way on both sides: an
occluder writes only cells it wholly covers at its farthest depth there, an object reads every cell
its box touches at its nearest. A hidden caster still casts. The studio path does not cull
(`render_parity` records why). `Renderer::occluded_objects` says how many it hid.

Tested three ways: **the frame is byte-identical** with and without, shadows included (a mutation that
drops hidden casters' shadows changes 117 of 65 536 bytes); against ground truth, random walls and
objects where every ray to what it calls hidden must hit a wall; and the buffer's cells read directly.

**Measured, 1280 × 720, a wall hiding everything else:**

| scene | no occluder | occluder |
|---|---|---|
| 2 026 spheres of 8 064 triangles, not casting | 23.0 ms | **8.0 ms** |
| the same, casting | 34.2 ms | **19.4 ms** |
| 19 882 cubes, not casting | 16.3 ms | **13.4 ms** |
| the same, casting | 17.3 ms | 17.9 ms |

**What it does not buy:** cheap geometry that casts. A hidden caster keeps its instance and its shadow
draws, so all it saves is the camera's passes, which for a cube is less than the 55 ns the test costs.
Each occluder is rasterised every view, so tens, not thousands. Occluders do not hide each other's
shadow casters, and nothing is automatic: a game has to mark them, because the box must be inside the
object and only a box mesh's bounds are.

Measuring it found a defect of its own: an object off screen that casts nothing went on to the
shadow-only list anyway (the classifier asks the material whether it can cast, not the entity whether
it does) and was built and uploaded for a pass that skipped it. Fixed; that alone took a camera turned
away from 19 882 such cubes from 19 888 instances to 7.

The rest of this section is the older question of the per-object walk.

### A7b (history). No occlusion culling — and frustum culling currently buys nothing

There is no hierarchical depth buffer, no query-based culling, no reprojected visibility. Frustum
culling **does** exist (`frustum_cull.rs`, with its own tests, and it culls shadow casters against
the cascades too) and is correct — measured 0 of 60 000 objects passing when the camera looks away.

But it saves no time, for the reason set out in F1: the per-object walk happens before the cull
decision, and it is the whole cost. Adding occlusion culling would land in the same loop and buy
the same nothing. The order of work is the walk first, then a culling strategy — and the tool for
the walk is already in the tree.

Measured in `occlusion_culling`.

**Re-measured 2026-11-03, and the walk was not where the time had gone.** The windowed demo now
read ~31 ms whether the cubes were drawn or culled, against 18.9 in August — a regression. Splitting
the walk with hard-coded early exits put almost nothing before the visibility decision (lookups and
the matrix maths: ~1.7 ms for 60 000) and ~19 ms after it — but in that scene the cubes behind the
camera are inside the sun's cascades, so they are not culled, they are *shadow casters*, and the
19 ms was the per-drawn-object work. With the sun off and everything culled the walk is ~2.6 ms
(43 ns per object). A headless probe timing `default_render_pass`'s CPU side (no compositor, which
at 1 a.m. had started throttling the window to ~48 Hz and flattened every windowed number to
20.8 ms) gave the split for 60 000 drawn cubes:

| change | CPU ms |
|---|---|
| before | 25.0 |
| `MotionHistory` a `Vec` indexed by entity id, not a `HashMap` swept with `retain` every frame (added 2026-11-01 with object motion blur) | 16.4 |
| the batcher stops cloning three `Arc`s per drawn object (only a new batch needs its own) | 15.9 |
| the batch map hashed with FxHash, not SipHash (keys are engine-made pointers and flags) | 14.1 |
| the transform sync rebuilds a `Transform`'s cached matrix only when it moved, without a change mark; propagation's visited set is a bitset, not a `HashSet` | **11.9** |

−52 %, every drawn object, every game. Everything culled: 7.4 → 5.8 ms, the transform pass alone
2.69 → 0.86 ms on a static scene. The sync had been writing every `Transform` through the
change-tracked path every frame — so `Changed<Transform>` matched the whole world, moving or not —
the same mistake already fixed for `GlobalTransform` (`set_global_matrix`), left standing one
component over. `Frustum::intersects_aabb` also stopped testing the n-vertex it
discards (half the plane work, the same decision bit for bit); not a measured win on its own.

### A7c. Motion blur (camera and object) and auto exposure — **CLOSED 2026-11-01**

**Camera motion blur: `PostProcess::motion_blur`** (shutter fraction, 0 = off, the default). The
composite pass reprojects each pixel through `previous_view_proj · inverse(view_proj)` (both
unjittered, per split-screen view, kept in `Renderer::previous_view_proj`) and averages the HDR
frame along that path with 12 samples, capped at 5 % of the screen. Tested: a turning camera loses
edge energy and a half shutter loses less than a full one; a still camera and the first frame are
bit-identical to the shutter closed. Four mutations red. In `motion_blur` it showed something else
first: **that demo's camera had never moved** — the simple scene's fly camera overwrote the pose
`drive` wrote, so the "sixteen times the speed, bit-identical" table below measured a still camera.
Re-measured with the camera actually orbiting: edge energy 1.000 / 0.994 / 0.964 at 1, 4 and 16
turns with the shutter at 0.5, and flat with it at 0.

**Object velocity, same day — the data layer this entry said was closed.** `gizmo_renderer::motion`:
`Renderer::motion_history` keeps each entity's model matrix frame to frame (advanced once per frame,
so a split screen's second view gets the same answer); the game path uploads it in step with the
instance buffer as the G-buffer pass's group 5, with both unjittered view-projections; and the
G-buffer gained RT4, `velocity` (`Rg16Float`, screen-UV motion — object and camera together). Two
cubes, one moved 0.3 m between frames under a still camera: the still one reads exactly 0, the moved
one 0.047 of the screen (= its 6 px at 20 px a metre); the first frame is zero everywhere. Three
mutations red. That took the G-buffer to 36 bytes per sample — WebGPU counts `Rgba8UnormSrgb` as 8,
so it was already at the default 32, not at the 28 its shader comment said — and native devices
now ask for up to 64.

**Object motion blur, same day.** The composite reads that target (group 4, native): geometry blurs
along its G-buffer velocity — object and camera motion — and the sky along the camera's reprojection
as before. Velocity exists only where an object *is*, so the background it just uncovered would read
zero and the smear would stay inside the silhouette; a neighbour-max search (McGuire et al. 2012,
without the tiles: eight taps along both axes out to the blur's reach) carries it out. Measured under
a still camera, one cube moved 0.3 m: its strip's edge energy 1 122 066 shut, 313 386 open (700 320
without the neighbour max), its trail reaching the background beside it (12 of 72 pixels without),
and the still cube's strip byte-identical. Transparent (forward) objects are not in the G-buffer and
take the velocity of what is behind them; opaque ones drawn forward write their own since 2026-11-11
(`fs_motion`; see the paragraph on unlit and baked-lit surfaces in A3).

**Auto exposure is built in** (`Renderer::set_auto_exposure`, off by default; on the forward-only path since 2026-12-30, built
there when it is asked for, and not under WebGL, which has no compute shaders). The loop this entry
asked for, closed without the CPU: `LuminanceReduce` measures, one compute invocation moves the
exposure toward `key / mean` in stops at `1 − e^(−dt·speed)` (separate `adapt_to_bright` /
`adapt_to_dark`, clamped to `min_exposure..=max_exposure`, snapping on the first enabled frame),
and the composite pass reads it from a storage buffer as group 3 — `Camera::exposure` becomes
compensation. Off, group 3 holds exactly 1.0 and frames are bit-identical (0 pixels, tested). Per
split-screen view, like TAA. Measured in `auto_exposure` (`GIZMO_AE_SENSOR=engine`): the two
stations' gap 131.0 → 35.8, frame time 0.52 → 0.54 ms (noise; the CPU-readback loop was 0.82). A
sunlit floor under a ten-times-brighter sun: 232 vs 119 off, 171 vs 135 on. Six mutations red — a
linear instead of log2 blend, swapped speeds, no clamp, no snap, the step never recorded, the
composite ignoring it. Not built: a histogram (it meters the mean), metering masks, physical camera
units.

The history below is how it got here.

**Motion blur.** Measured in `motion_blur`: three camera speeds captured at the same angle give
edge energy `9.977 / 9.977 / 9.977`, and the frames differ only in the HUD text — sixteen times
the speed, bit-identical pixels. The frame is a zero-duration sample. Object motion blur is closed
at the data layer: `InstanceRaw` carries only `model`, no previous `Transform` is kept anywhere,
and none of the G-buffer's four targets is velocity.

What exists is most of the camera half: TAA already keeps the previous unjittered view-projection
and the G-buffer already writes `world_position` — the two inputs a camera-blur shader needs.

**Auto exposure.** The actuator is live and has authority. Measured in `auto_exposure`: a bright
and a dark station differ 2.64× in mean luminance and neither drifts over 580 frames (+0.128 and
+0.015 — capture noise). Sweeping `Camera::exposure` 0.5 → 4.0 moves screen luminance 31.8 → 130.4,
more than enough to close that gap.

**The sensor is writable, and that corrects what this entry used to say.** It read "the sensor does
not exist"; what does not exist is a *built-in* one. `PostProcessState::hdr_texture` is
`RENDER_ATTACHMENT | TEXTURE_BINDING | COPY_SRC` with texture, view and bind group all public, so a
game can read the frame it is about to tone-map. The demo now does: read back, sample every eighth
pixel, drive `Camera::exposure` toward `0.18 / measured`. It lands exactly where the arithmetic
says (0.3656 → 0.492, 0.0534 → 3.370) and closes 82 % of the gap between the two stations
(118.18 → 20.93 in rendered brightness).

**The reduction landed 2026-08-24** as `gizmo_renderer::luminance::LuminanceReduce` — two
dispatches, tile partials then a final sum, `sums[0]` holding the mean. Four unit tests pin it
against known inputs: a flat frame, a half-black/half-white split (which is what catches a tree
reduction dropping tiles), Rec. 709 weights rather than a plain average, and an infinite texel not
poisoning the mean.

**And measuring it corrected the estimate above.** The demo now runs four modes as four separate
runs and times whole frames rather than one call:

| mode | mean frame (two runs) | sensor call |
|---|---|---|
| no sensor | 0.168 · 0.200 ms | — |
| CPU frame readback | 0.825 · 0.822 ms | — |
| GPU reduce + 4-byte readback | 0.785 · 0.787 ms | 7.1–7.2 ms |
| GPU reduce, **no readback** | 0.185 · 0.199 ms | **0.002 ms** |

Recording the reduction costs 2 µs, as expected. What was wrong was the conclusion drawn from it:
adding a reduction buys nothing on its own. Reducing on the GPU and then reading the answer back
(0.785) beats pulling the whole frame (0.825) by **5 %**, because both do the same thing — stall on
`poll(Wait)` — and whether the copy is 4 bytes or 4 MB barely matters. The win is in **not reading
it back at all**, and its size should not be quoted from one run: `gpu-only` measured 0.017 ms above
the baseline in the first and 0.001 ms *below* it in the second, so it sits inside the noise.

`LuminanceReduce::result_buffer()` is where the number stays. Feeding it to the next frame's
post-process — closing the loop without the CPU ever seeing it — is the remaining work, and needs
`post_process.wgsl` to read exposure from that buffer.

### A7d. Planar reflections — **landed 2026-11-06**

**`PlanarReflection`** on a flat unlit mesh: each frame the scene is drawn again from the camera
reflected in its plane, with an oblique near plane on the mirror so what stands behind it is clipped
in every pipeline, and copied into the mirror's own texture. The mirror's pipeline looks that up by
screen position with a Schlick rise (`reflectance` 1 is a mirror, 0.02 is water or glass). The capture
is HDR from before the post chain, so it is exposed and tone-mapped once, with the frame.

Tested: the cube behind the camera shows in the mirror on its own side of the picture and what is
behind the mirror does not (red when the oblique plane or the left-right flip is removed); pure maths
that the flipped capture lands exactly on the mirror image and that the near plane lies on the mirror;
a mirror out of view or seen from behind captures nothing; a second mirror is not in the first one's
picture. Looked at too: positions match the arithmetic by hand.

**What it costs:** one more full draw of the scene per mirror in view, shadows included. On a nearly
empty scene at 1280 × 720, 5.4 → 7.7 ms; it scales with the scene. `Renderer::planar.captures` says how
many ran.

**On water, the same day:** `PlanarReflection::water()` on a `Material::with_water` surface. The Gerstner
normal pushes the look-up so the waves break the picture up, falling off with distance, and the shader's
Fresnel mixes the real reflection in where it used to add a constant sky colour (a pillar standing in
the water: 1 401 red pixels below its foot, 185 different two seconds later, none without the
component). Water without the component is the same shader as before, not one byte different. The
water's own texture is not read while it reflects, and seen from underwater it has no capture and draws
plain. The plane is the surface at rest: what touches the water sits slightly off a tall wave.

**What it does not do:** no blur (every mirror is perfectly sharp, roughness is ignored); mirrors do
not appear in each other or in a reflection probe, so no mirror-in-a-mirror; it draws plain in the
studio (`render_parity` records why). Split screen drew it plain too until 2026-11-10: every view now
captures its own just before it is drawn — a split-screen view and a camera that draws into a texture
alike — one more scene draw per mirror per view that sees it
(`a_mirror_in_a_split_screen_view_reflects_for_its_camera`). The reduced path has it and its shader is validated under the web
schema, but **it has not been run in a browser or on a phone.**

Before this entry, and what the demo `mirror` still records: no reflection-plane concept, no oblique frustum, no stencil buffer, and a render target cannot be
bound back onto a material (same `pub(crate)` wall as C1). What remains is SSR, and
`mirror` puts a number on what it cannot do: a red column facing a smooth metallic floor
contributes +7.91 of red−blue to it while on screen and **exactly nothing** once it moves behind
the camera. Showing what the camera cannot see is the case a mirror exists for.

### A8. Render-world extraction — **CLOSED 2026-11-10** (runtime components 2026-11-08, hot-patching 2026-11-09)

Measured in `ecs_absent_apis`:

- **No second world.** Rendering reads game components directly (measured: `set_render` sees 4
  live components with no extraction step). Cheaper and simpler; the cost is that render cannot
  run in parallel with game logic. **Under way since 2026-11-09.** The mechanism exists in
  `gizmo_core::extract::Extractor`: a second world kept a copy of chosen component and resource
  types, entities arriving with the original's exact handle (`World::spawn_at`), only what changed
  since the last run copied, removals, despawns, recycled ids and a cleared original followed. Seen in
  `render_world`: the picture is drawn from the copy alone, and stopping the copy (Space) freezes it
  while the game goes on. **Stage 2, 2026-11-09: the draw no longer writes the world.** The game
  path is two public halves: `prepare_frame(&mut World, &mut Renderer)` does everything a frame
  writes that the game can see (clocks — tweens, typewriters, the screen fade and now the
  `CameraShake` clock —, terrain/cloth/soft-body meshes, transforms, material sync, skeletal and
  sprite animation, bone attachments, GPU physics submit/readback, particle emitters, the
  lifetime warning, the end of the debug-line frame), and `draw_frame(&World, …)` /
  `draw_viewports(&World, …)` draw, writing only the `Renderer`, so the compiler holds them to it.
  What the draw used to write moved: the shake is applied to a copy of the camera (`shake_view`)
  instead of moving `Camera`/`Transform` and undoing it; emitters are stepped in the preparation
  and this frame's spawns are the `ParticleSpawns` resource, replaced every frame, which the draw
  uploads; the game's `Gizmos` lines are moved into a `GizmoFrame` resource the draw reads, where
  the draw used to clear them; a probe's `captured` flag became a `capture_request` counter the
  renderer compares with the request it last captured (`ReflectionProbeGpu::captured`);
  `RenderStats` is kept in `Renderer::render_stats` and published by the caller
  (`publish_render_stats`). The draw cannot clear what it reads, so it must not act twice on it:
  `ParticleSpawns` is numbered and the particle system uploads a batch once (`spawn_batch`), and a
  new `ReflectionProbe` starts at a request no earlier probe had, so a level restarted in place,
  whose probe gets the old one's exact handle back after `clear_entities`, is still captured. Debug
  lines are an overlay: probe faces and mirror views no longer draw them (the first draw of a frame
  used to consume them, so a capture took them and the main view lost them). `default_render_pass` and `render_viewports` are the three calls in a
  row, with the same pictures. Tested by `systems/render/frame_split_tests.rs`. `render_world` now prepares
  the game world, extracts, and hands the copy to `draw_frame`. Not yet wired at stage 2: no app owned a render
  world (the demo's render hook made the three calls itself), and `gizmo-studio`'s pipeline still
  does its own per-frame work rather than calling `prepare_frame`. **Stage 3, 2026-11-09: the draw reads nothing a
  copy cannot carry.** Three things it read could not be copied, and each now has a form that can:
  `Assets<T>` numbers its changes (an entry added, inserted or taken with `get_mut` takes the next
  revision; its storage is private now, read through `get`/`iter`/`len`), and `Extractor::assets::<T>()`
  keeps the copy's map under the same ids, cloning only the entries that changed, so a `Handle<Mesh>`
  copied onto an entity resolves in the copy; underwater fog asks `WaterVolumes`, the physics world's
  fluid zones handed over by `prepare_frame` and rewritten only when they change (`water_at` is now a
  function over a slice of zones, which `PhysicsWorld::water_at` calls too); `VisibilityIndex` is
  `Clone`. Under it, a core change the copy needed: **a resource keeps the tick of its last write**
  (an insertion, or a mutable dereference of `ResMut<T>` / a write guard; reading through a write guard
  is not a write), read with `World::resource_change_tick`, `World::is_resource_changed` or
  `Res::is_changed` / `ResMut::is_changed`, and the extractor copies a resource only when it was written
  since its last run — it used to clone every resource every run, which for an index is a tree a
  frame. Tested by `frame_split_tests::a_frame_drawn_from_an_extracted_copy_is_the_frame_drawn_from_the_original`
  (a handle-drawn cube, an index culling a cube it does not hold, the camera under water: the copy's
  picture equals the original's to the pixel, and taking any one of the three out of the copy changes
  it), `extract::tests` and `tests/resource_changes.rs`. `render_world` draws its cubes through handles. **Stage 4, 2026-11-09: the engine's own render hooks
  draw from a copy.** `RenderWorld` (facade, `systems::render`) owns the copy and `render_extractor()`,
  which copies every component and resource the draw reads — 47 component types (13 of them behind
  `ui`), 9 resources (one behind `physics`, one behind `ui`), the mesh and material maps; `RenderWorld::frame` is `prepare_frame` on the game,
  extraction, `draw_frame` on the copy, `publish_render_stats` on the game. `SimpleApp` and
  `with_scene_render` draw with it. The list is held to the draw by
  `render_world_tests::the_copy_holds_every_type_the_draw_reads`, which reads the draw path's source
  for the types its `query`/`get`/`get_resource` calls name and fails on one that is neither copied nor
  handed over by the preparation in another form, and by
  `a_render_world_draws_every_frame_of_a_changing_game_as_the_game_itself` (moved, spawned, hidden,
  despawned, recoloured, a light dimmed: the copy's picture equals the game world's on every frame).
  One more write the draw made, found by the inventory: a `LocalizedText` resolved at draw time
  recorded a missing key in the `Locale` (a lock behind `&self`), so drawn from a copy the game
  would never have heard of it. The preparation resolves labels now (`resolve_localized_texts`,
  into a `LocalizedLabel` written only when the string changes; the editor's pipeline runs it too)
  and the draw reads the label. `Extractor::copies` says what an extractor copies. **Stage 5, 2026-11-09: the `Renderer` is not a
  resource of the game world.** The app keeps it (a field of `App`, taken for the frame's draw and
  given back), and the game world holds a `GpuContext` instead: the `Device`, the texture layout,
  the shared asset cache, and uploads only into what it has just made — there is no queue to write
  an existing buffer with (a `compile_fail` doctest holds that). The lazy asset loader, the asset
  server's mesh uploads and texture streaming go through it; the editor's viewport targets are given
  the renderer explicitly; fracture dust, which the app loop wrote into the GPU particle ring during
  the update, is made on the CPU (`explosion_particles`) and added to the frame's `ParticleSpawns`
  by the preparation (`fracture_dust`, which the editor's pipeline uses too); the two demos that
  reached the renderer from a system or the UI (`anisotropy`, `decal`) set it from their render
  hook. `World`, `RenderWorld`, `Renderer` and `GpuContext` are asserted `Send`. **On the race the
  previous stage recorded:** there is none of the kind it named. A bone buffer the preparation
  rewrites cannot be seen half-written — `queue.write_buffer` stages the bytes and applies them whole
  at the next `submit` — and the preparation needs `&mut Renderer`, so it cannot run while a draw
  holds it. What could go wrong is a write from the game's side *during the update*, landing in the
  middle of a draw that submits per view: that is what this stage closed, by taking the queue out of
  the game's reach. **Stage 6, 2026-11-09: the frame is a sync point and a draw** (still inline,
  still one thread). `gizmo_app::RenderStage` is a render hook in the two halves a render thread
  splits it into: `prepare(&mut World, &mut Renderer)` at the sync point, `draw(encoder, view,
  &mut Renderer)` with no world; `App::set_render_stage` installs one, and `RenderWorld` is one
  (`prepare` publishes the last draw's cost, prepares and copies; `draw` draws the copy).
  `with_scene_render` and `SimpleApp` use it. The loop prepares the stage *before* asking the
  swapchain for an image, so a frame that is never drawn (occluded, resized, timed out, the first
  frame of a new window) still does what the frame does to the game world — before, the whole hook
  was skipped with the picture. The overlay UI is split the same way: `EguiContext` runs the UI and
  closes the frame (`end_frame`: platform output, tessellation) on the game's side, and an
  `EguiPainter`, which holds the `egui_wgpu` renderer and none of the window, paints the
  `EguiFrame` in the draw; the editor's viewport targets are synced at the sync point with the
  painter. The app holds one render hook (an enum), so a second one replaces the first rather than
  being silently outranked. `RenderWorld::frame_viewports` is gone — `draw_frame` already draws
  the viewports when a camera has one, and the variant skipped planar reflections. **Stage 7, 2026-11-09: the render thread.**
  `App::with_render_thread()` runs the draw and the overlay paint on a thread of their own
  (`gizmo-render`), overlapping the next frame's update; the sync point waits for the frame in flight
  and gets the draw's side back — the renderer, the egui painter and the stage, one value, in one
  place at a time (`FramePipeline`, generic over that value so the hand-over is tested without a
  GPU: the overlap, the order, the report, a panic in the draw reaching the sync point, a drop
  finishing the frame in flight). Opt-in, because the overlap is a frame of latency between the
  game and the picture; only for a render stage (a `set_render` hook is handed the game world in the
  middle of the draw — such an app draws at the sync point and says so once at start); and on
  wasm32 there is one thread. Window events that need the renderer (a resize, the surface going or
  coming back) sync first. A draw's report (the screenshot request's exit) reaches the loop at the
  next sync. The swapchain image is acquired inside the draw, so the acquire, the paint, the submit
  and the present all go with it. One fix on the way: a frame whose image could not be acquired
  returned early from the loop, before `Input::begin_frame` — so that frame's key edges and mouse
  delta were seen again by the next update. **Stage 8, 2026-11-09: the editor prepares its frame
  with the game's `prepare_frame`.** `gizmo-studio`'s pipeline kept a hand-made copy of most of
  the preparation (each piece added the day it was found missing), on a delta of its own
  (`animation_delta`, zero on ⏸). Its pause is on the clock now — `Time::set_paused`, held from the
  editor's mode every frame, separate from the game's `time_scale` and leaving it as the game set
  it — so the editor calls `publish_render_stats` and `prepare_frame` and then draws from a world it
  only reads (`draw_studio_frame(&World, …)`). Three writes left the editor's draw with it: particle
  emitters stepped there by the raw frame delta (they emitted under ⏸; the draw uploads the
  prepared `ParticleSpawns` now), the editor's frustum and AABB lines added to the game's `Gizmos`
  and the clear after them (they go into a copy of the `GizmoFrame`, and the last fixed step's lines
  are no longer cleared), and the `RenderStats` resource (kept on the renderer and published at the
  next preparation). `render_parity` counts `prepare_frame`'s body as the editor's code when the
  editor calls it, and asserts that the editor runs none of the preparation's drivers a second time.
  Found on the way, a regression of stage 5: the editor's shader hot-reload asked the game world for
  the `Renderer`, which is no longer there, and logged a rebuild that never happened. The update
  asks for one now and the render hook, which holds the renderer, does it. **Left open at this stage**, and closed by the next two: whether the engine's own paths should turn
  the thread on by default (stage 9), and the hooks of individual demos that call
  `default_render_pass` themselves (stage 10). **Stage 9, 2026-11-10: the render thread is
  the default, and the loop paces itself.** Measured in a window first (`demo/src/bin/render_thread.rs`:
  a grid of turning cubes, `--work MS` of game work, frame period and the time from the start of a
  frame's update to the end of its draw). On the loop's thread against a render thread: no frame
  rate lost anywhere, and 20–36 % gained with 8 ms of game work — but with a light update the
  thread added 3 ms (2 000 cubes) and 8 ms (20 000 cubes) of latency for no frame rate, because the
  update started at once and then waited for the draw at the sync point holding old input. So the
  loop now paces itself (`gizmo-app`'s `pacing`): the render thread reports how long each frame kept
  it busy (`DrawReport::busy`), the loop measures its own busy time between handing a frame over
  and coming back for it, and while the draw is the slower side the next update starts that much
  later less a margin — the loop waits in the event loop (`ControlFlow::WaitUntil`), where window
  input keeps arriving, instead of at the sync point. The delay falls fast and rises slowly (a delay
  the draw no longer needs costs frame rate). Measured again on the final code: frame / latency,
  inline against threaded — 2 000 cubes 3.9 / 2.6 against 4.2 / 3.9 ms (an earlier run: 4.3 / 2.7
  against 3.4 / 3.4), with 8 ms of work 11.0 / 10.0 against 9.2 / 10.1; 20 000 cubes 20.8 / 19.7
  against 19.5 / 20.5, with 8 ms of work 27.4 / 26.3 against 19.9 / 26.2; the same shape with
  vsync. So: 19–37 % more frames with game work at the same latency, and with a light update the
  same frame rate within the noise and up to 1.3 ms more latency. So a `RenderStage` draws on a render thread by default on
  native targets, and `App::with_render_thread(false)` keeps the loop's thread; only an explicit
  `true` with a hook that cannot be drawn there is warned about. Checked in a window on 19 demos
  with a screenshot at frame 150 (egui overlays, text, picking, physics, decals, occlusion, an
  orthographic camera): every one exited cleanly with its picture, 14 of them on the render thread
  (the other five replace the stage with a `set_render` hook of their own). Before the flip, an
  eight-agent review read the threaded path for what a default would break, each finding checked
  by a second agent trying to refute it. What it found and what came of it: the swapchain was
  configured again on the render thread, where configuring waits for the GPU to go idle and a
  texture the game uploads during that wait fails the wait — wgpu raises it, and with no handler
  that is a panic; the draw now only reports a stale swapchain (`DrawReport::reconfigure`) and the
  loop configures it at the sync point, where it is the only submitter. The frame still in flight
  at exit is finished on the main thread before anything else is dropped (a panic in it was
  discarded by the join, and the surface — which holds the window — was dropped after the window,
  on the render thread; on macOS the last window handle must go on the main thread). A draw that
  panicked with an egui frame in hand aborted debug builds (epaint's "unapplied deltas" assert
  during the unwind); the frame clears itself only while unwinding. The crash dialog for a draw's
  panic named the pipeline's line; the hook now keeps the render thread's location and the sync
  point's panic carries it. The draw's time is recorded in the `FrameProfiler` as `draw` at each
  sync point (`record_scope`), since a render thread's draw runs outside every scope.
  `occlusion_culling`, whose table splits a frame's cost by subtracting frame times, draws on the
  loop's thread. And one defect older than the thread, high: geometry rebuilt every frame (cloth,
  rope, soft bodies, a vision cone) leaked an upload per frame — see the commit before this one.
  **Not done, and why:** two findings could not be confirmed from the code, and the second agent on
  one of them refuted it. On macOS, wgpu-hal 30's Metal acquire reads `NSView.window` and
  `NSWindow.occlusionState` on the thread that acquires — getters on live objects, off the main
  thread, inside an API wgpu documents as thread-free; a Main Thread Checker would report it. On
  Wayland, a present on the render thread can commit window state winit applied during its
  dispatch, before the app saw the matching `Resized` — a one-frame geometry mismatch while
  resizing, and with integer scaling (no fractional-scale protocol) and an odd window size,
  possibly a protocol error. Neither is reproducible on this machine. One behaviour change, deliberate: an entity
  parented to a shaking camera is no longer shaken with it (it was moved by the camera's shaken
  `Transform` and left with that `GlobalTransform` after the undo; the camera's yaw and pitch shake
  never reached it). **Stage 10, 2026-11-10: what a game adds to the frame goes on the stage, and
  the demos draw this way.** 57 demos drew through a `set_render` hook of their own that ended in
  `default_render_pass`, so every one drew on the loop's thread, and each hook did whatever had been
  convenient there. Sorted by what the hooks did, a game adds three things to a frame, and each has
  a place now: renderer settings from the game's state (a bloom strength kept in a resource, a pass
  switched off, a buffer of the game's own filled from it) go in `RenderWorld::with_settings(|game,
  renderer| ..)`, run at the sync point before the frame is prepared, with the game world
  read-only; a pass of the game's own over the finished frame goes in `RenderWorld::with_pass(|copy,
  encoder, view, renderer| ..)`, run on the draw's side with the copy; and what writes the game world
  goes in the update (`add_update_hook` runs where the hook did, after the systems). A demo with GPU
  state of its own (`beamng`'s FEM, `auto_exposure`'s sensor, whose reading comes back to the game) is
  a `RenderStage` of its own around a `RenderWorld`. Constant settings moved to the setup, once
  (`resize` rebuilds only what exists, so a pass switched off stays off); geometry a hook rebuilt with
  the device is `MeshData` built in the update. `with_scene_render`'s stage is a `RenderWorld` with
  settings, and `RenderWorld` is in the prelude. Tested by
  `frame_split_tests::a_stages_settings_reach_its_frame_and_its_pass_draws_over_it`: a setting read
  from a resource the copy does not carry reaches the frame it is set in, and a pass is handed the
  copy and draws over the finished frame, on another thread. One demo keeps a raw hook, `fluid`, a
  renderer of its own; `render_to_texture`, which drew a second camera into a texture by flipping
  `primary` between two `default_render_pass` calls — preparing the frame twice — draws it through a
  `CameraTarget` (§A5b). Found on the way: `ssr` and `mirror` had drawn no reflections
  since 2026-11-02, when the simple scene's setup began switching SSR off and nothing turned it back
  on, so their switches and knobs moved nothing. Each turns it back on in its setup with
  `Renderer::enable_ssr` — with `enable_ssgi` and `enable_volumetric`, the way back from `= None`,
  which the renderer's construction builds the three through too: three demos (`ssr`, `mirror`,
  `anisotropy`) had rebuilt a pass by hand, repeating the constructor's arguments and a size that had
  to be the renderer's own (`golden_render_tests::a_pass_freed_and_enabled_again_draws_the_frame_the_construction_draws`); `showcase`'s
  post-process sliders went to `update_post_process` from the hook and the frame's own grade
  overwrote them before the draw (they write the camera's `PostProcess` now); `water_demo` carried a
  screenshot path of its own, which `GIZMO_SCREENSHOT` does; `fluid_rigid` and `showcase` ran
  `gpu_physics_submit_system` a second time each frame (the preparation runs it); and the asset
  loader ran only when the game world held an `AssetManager`, so a plain `App` that spawned
  `MeshData` drew nothing and was not told. The loop ran it only then because the loader walked
  every live entity and asked each for seven components — its cost grew with the world, not with
  the work. It visits only the entities carrying a source now (`MeshData`, a `MeshSource` without a
  mesh, a `MaterialSource` without a material), makes its white fallback texture only when something
  is missing, and every app starts with an `AssetManager` (`AssetPlugin`;
  `update_hook_tests::every_app_starts_with_an_asset_manager_for_the_loader`).
- ~~**Component registration is typed.**~~ **Closed 2026-11-08:** `World::register_component(ComponentDescriptor::new(name,
  layout))` defines a component with no Rust type — drop and clone glue optional (`unsafe` `with_drop` / `with_clone`), table or
  sparse, mutable or not — and returns a `ComponentKey`, which is what storage, queries, hooks and the scheduler are keyed by for
  types too. `insert_by_key` / `remove_by_key` are `add_component` / `remove_component`'s own path; `DynamicQuery` reads and
  writes by key with `with`, `without`, `changed` and `added`; `DynamicSystem` runs one in a schedule with its access declared, so a
  dynamic write of `T` and a typed `Query<&mut T>` never share a batch (`tests/dynamic_components.rs`). `clone_entity` refuses an
  entity carrying a component with drop glue and no clone glue, and says which. A scene or snapshot saves what a type registration
  can serialise, so a runtime component is not saved; the snapshot counts it as dropped and says so.
- ~~**No immutable components.**~~ **Closed 2026-11-07:** `impl_component!(T; immutable)`, and `&mut T` in a query is
  a compile error.
- ~~**No system hot-patching.**~~ **Closed 2026-11-09:** the default-off `hotpatching` feature calls every
  system, run condition, `pipe` stage, observer, hook and `DynamicSystem` body through subsecond's jump
  table (`gizmo_core::hotpatch`), and the app layer connects to the Dioxus CLI. Verified end to end with
  `dx serve --hot-patch -p demo --bin hot_systems --features hotpatching` and `dioxus-cli` 0.7.10: a system's
  returned line was edited while it ran, the patch took 1.7 s, the next line was the new text and the counter
  carried on from 5 to 6. Subsecond's own limits hold: debug builds, the binary's own crate, bodies but not
  parameter lists or component layouts. Shaders were already hot-reloadable (`demo/assets/shaders/*.wgsl`).

---

## B. Effects that exist but cannot be shaped

The effect is there and — where it was measured — it is correct. What is missing is the ability to
author it. The middle column is what a full implementation offers.

| Effect | Full capability | Gizmo | Measured in |
|---|---|---|---|
| Screen-space reflections | 6 knobs | **8 shaping fields since 2026-08-24** — `SsrParams::{roughness_cutoff, fade_start, fade_end, max_distance, max_steps, thickness, start_offset, edge_fade}`, one uniform per frame. Plus `enabled` (2026-08-23). **What it finds replaces the environment since 2026-11-07**, weighted as the lighting pass weights it and in a metal's colour: a red cube on a polished metal floor under a blue sky moves red up 150 and blue down 207; it was added on top at a dielectric's Fresnel, so metals barely showed it. Measured: five of them move 11–19 % of the frame; `max_steps` moves nothing on that scene because the reflection is found on the first step, which is a property of the fixture rather than of the field. **The march is in screen space since 2026-11-19** (`step_size` → `max_distance`, 48 steps): it walked equal world steps and reached 20 m, so a street's reflections a hundred metres off were never found; now the ray is walked across the screen until it leaves it, a hit is a crossing within one step, and five bisections place it (a mirror floor shows a tower 120 m off). **Glossy since 2026-11-19**: a resolve spreads each reflection over the surface's lobe, along the normal's axis on screen and narrower across it by N·V (`ssr_blur.wgsl`), so a rough floor streaks what it reflects; no noise, no TAA needed. Since 2026-11-19 the march and the resolve read a half-resolution geometry (distance and folded normal, `ssr_prepare.wgsl`) instead of the full-resolution G-buffer, a third cheaper. Still absent: a hierarchical depth march, secant search | `ssr` |
| Tone mapping | 7 curves + dither | **6 curves** — `TonemapCurve::{None, Reinhard, ReinhardExtended, Aces}` since 2026-08-24, and **`AgX`** and **`PbrNeutral`** (Khronos) since 2026-11-02, via `Renderer::tonemap_curve`, **default still ACES** and locked as such in three places, because every existing scene was authored under it. Measured on one scene: the first three differ from ACES by 4.91 / 7.20 / 5.41 % of pixels; on a bright frame the means are ACES 183.2, None 185.1, Reinhard 164.8, AgX 174.5, PBR Neutral 175.1, and AgX vs Neutral differ on 16368 of 16384 pixels; routing AgX to ACES fails the test. **Deband dither since 2026-11-02** (`Renderer::deband_dither`, off by default): half an 8-bit step of noise in the display encoding — on a dim gradient 80.3 % of neighbouring pixels were equal, 59.3 % with it, the mean unmoved (56.143 → 56.145). `TonemapCurve::ReinhardLuminance` since 2026-11-07, so seven. **The browser and a phone had none of it until 2026-11-08:** their composite applied fixed ACES to the frame as it came, so the curve, `Camera::exposure`, the dither and the vignette did nothing there. The curves, the vignette and the dither are one file now, `post_common.wgsl`, in front of both composites, and the reduced one takes the curve and whether there is a dither, vignette or grain as pipeline constants, built again when they change (`post_process::sync_composite`): a phone compiles one curve and nothing it does not use. A GPU test runs that composite on the desktop against each formula; taking the exposure or the vignette out of it fails the test. The vignette's 0 is no vignette now, as `PostProcess::vignette` always said: the shader's formula took the corners to 73 % at 0. **Looks change:** at the renderer's default 0.25 a desktop frame's corners are lighter (about 75 % where they were 52 %), and a browser or phone frame gains the vignette it lacked. **What it costs a phone:** Nişancı upright, twenty readings each, alternating: 113.5 and 112.4 fps before, 106.8 and 107.9 after, so 3 to 5 % at the defaults; with the vignette at 0, 111.4 and 107.8 against 108.8 and 107.3 with it, so the vignette is about 1.5 % of that and inside the noise. A game that wants the frames back sets `Renderer::vignette_intensity` to 0, which compiles it out. SBDT, Tony McMapface and Blender Filmic are each defined by a look-up table, and **since 2026-11-08 the engine reads one** (`color_lut::ColorLut`, from a `.cube` file, through `Renderer::set_color_lut`): as a grade after the curve (`LutDomain::Grade`, what a grading tool writes) or in the curve's place, fed `x / (1 + x)` (`LutDomain::Reinhard`, how Tony McMapface and SBDT are made) or `log2` between two exposures (`LutDomain::Log2`, how Filmic and AgX looks are made), on both composites through one shared function, the forward-only one taking the mode as a pipeline constant. A table that swaps red and blue turns a red wall (225, 99, 59) blue; an identity grade moves the frame by at most 2 of 255; an identity table fed `x / (1 + x)` gives what the Reinhard curve gives; taking the grade out of the shader fails the test. The tables themselves are not shipped: each has its own licence. On the phone the table costs nothing while none is set (107.1 and 108.9 fps before, 108.6 and 107.0 after) | `tonemapping` |
| Bloom | 7 knobs | **5** — `intensity`, `threshold`, since 2026-11-07 `Renderer::bloom_softness` and `bloom_energy_conserving`, and since 2026-11-21 `Renderer::bloom_scatter` (0–1, default 0.7). Since 2026-11-21 it is a **mip-chain bloom**, Unreal's and Call of Duty: Advanced Warfare's: the bright part filtered down a chain of half-size levels with Jimenez's 13 taps and back up with a tent, each level taking `scatter` of the one below it (`PostProcessState::record_bloom`). Seven levels at 1080p. The weights add to one, so the light it spreads is the same at any scatter (`the_bloom_keeps_the_light_it_spreads_and_spreads_it_further_with_the_scatter`: 2,560 → 2,560 / 2,554 / 2,549 at scatter 0 / 0.7 / 0.95, the share past 32 px 0 / 20 / 60 %). It replaced a 9-tap separable blur of the full frame (`bloom_radius`, `bloom_iterations`), whose halo barely left a small source; a ring 32–56 px round a saturated cube now reads 82.6 against 57.3 without bloom. The scatter is renderer-wide rather than a per-camera `PostProcess` field. Still absent: per-level tints (Unreal's six), a convolution (FFT) bloom, per-camera scatter. On the forward-only path a game asks for it, `Renderer::forward_only_bloom` (since 2026-12-30, the lens flare with it; its cost on a phone is not measured). Since 2026-11-21 an image-based **lens flare** beside it (`Renderer::lens_flare`): eight ghosts and a halo of what is brightest, thresholded on the half-size level and blurred down to a sixteenth; no lens dirt texture or starburst yet | `bloom_3d` |
| Depth of field | 6 optical knobs | **All six since 2026-11-14** — the blur's mode is `DofBlur` (`PostProcess::dof_blur`, `Renderer::dof_blur`): a lens's bokeh, round or an iris of `blades` turned by `rotation` (each tap pushed out to the polygon), or a gaussian (taps weighted `exp(−4.5 r²/R²)`); a far bright square on black keeps 4× the light near its middle under the gaussian (10.6 against 2.7, linear), a hexagon turned a whole side is the same frame byte for byte and half a side is not (24000 apart), and the editor sets it with the aperture and the farthest distance, which had no slider (`depth_of_fields_blur_has_the_shape_it_is_given`, `the_panel_sets_the_lens_and_the_blurs_shape`). Since 2026-11-07 — `PostProcess::with_lens(focus, f_stops, max_blur)` is a thin lens: the focal length comes from `dof_sensor_height` (Super 35 unless set) and the camera's field of view, and a 50 mm f/2 at 5 m gives a radius of 3.65 texels at 10 m on 1080 lines, worked by hand in the test. `dof_max_depth` limits what a sky counts as. The focus band stays beside it. Blur radius is in texels of the frame (it was fractions of a 1920×1080 one), 24 taps on the golden angle, and a sharp thing no longer glows on the blurred background behind it (11944 → 2315 in the frame's middle third). A blurred foreground spreads over what is in focus behind it, which stays sharp: each pixel looks for it in 12 depth taps, with no pass of its own, at that cost per pixel while depth of field is on | `depth_of_field` |
| SSAO | 5 quality levels + temporal denoise | **3** — `strength`, and since 2026-11-02 the sampling radius and depth bias (`SsaoState::set_shape(queue, radius, bias)`, defaults `SSAO_DEFAULT_RADIUS` 0.5 m / `SSAO_DEFAULT_BIAS` 0.015, the shader's old literals — setting them explicitly changes no byte). Measured, a cube on a floor, darkening summed over a band of floor below it: 237 at 0.5 m, 2584 at 2 m (rows only the wide radius reaches: 0 → 842); the shader keeping its literal fails. **Closed 2026-11-07:** a flat floor no longer darkens at all (0 pixels moved of 16384): a sample must find its occluder above the surface's plane, off-screen samples leave the denominator, and the blur's loads past the frame are clamped, which were a band 15 levels dark along the top and left. `SsaoState::set_quality(SsaoQuality::{Low, Medium, High, Ultra})`, 8 to 64 samples. **Closed 2026-11-16 — the halos:** the blur and the upsample keep to one surface (a neighbour counts if it is on the pixel's plane and near its point, from the G-buffer's position and normal), so a near object's edge no longer takes the darkness of a corner behind it (78 of 256 pole pixels → 0, `ssao_does_not_bleed_across_a_silhouette`); the range falloff ends at twice the radius instead of trailing off for ever (50 % at 2r, 16 % at 4r), so a near object lays no shadow on a wall a metre or two behind it (492 pixels → 0, `ssao_lays_no_halo_from_a_far_occluder`); and the sample kernel is stratified (van der Corput heights, golden-angle turns, its lengths on their own strata) rather than random, so more samples are a better estimate — away from 64: 8 reads 2418, 16 2169, 32 2024, where the random kernel's 16 and 32 had changed places with any change to the pass. No temporal stage: the noise tile is two half-resolution pixels and the blur is five, so the noise is gone before the frame sees it | `ssao` |
| Anti-aliasing | 5 techniques | **3** (FXAA, SMAA since 2026-11-08, TAA) | `anti_aliasing` |
| Shadow bias | 2 knobs | **2 since 2026-11-02** — `ShadowSettings::with_bias(depth, normal)`, multipliers on one calibration since 2026-11-11 (depth 4.2 cm, slope-scaled, and a normal offset of 2 cascade texels, on every lit path; the baked-lit path had a flat 16 cm of its own, the forward one took no normal multiplier and the volumetric pass no depth one), and 1/1 was bit-identical to before. Carried in `SceneUniforms::shadow_bias`, appended (fixed part now 608 B). Measured, a cube 10 cm over a floor: 76 shadow pixels by default, 53 with ×50 depth, 34 with ×50 normal (52 and 12 while the cascades drew a solid's back faces); either multiplier ignored fails. Both at zero show next to no acne in that scene, though the cascades hold a solid's lit faces since 2026-11-11 — 79 pixels against 76: the shadow pass's own slope-scaled depth bias covers a high sun | `shadow_biases` |
| Distance fog | colour / falloff / mode | **4 baked presets** + a blend factor, and since 2026-11-02 **`Renderer::fog`** (`Fog::new(color, density).with_height(falloff, base)`), which replaces the preset's fog outright — colour, density, height falloff, base height — so fog no longer has to come with a preset's sky and mood. Two vec4s appended to `SceneUniforms` (fixed part 560 → 592 B, light ceiling 1015 → 1014). Measured, a white wall 40 m off (centre RGB): preset 213 214 215, red fog at 0.1 → 232 44 45, density 0 → 225 225 226; the override ignored fails. **Found while building it:** the height integral divided by `falloff × dir_y` and only guarded `dir_y`, so a fog that does not thin with height gave NaN and vanished; the guard is on the product now (blue fog with falloff 0 → 99 100 231). `FogMode` since 2026-11-07: exponential, squared, linear (a wall at 40 m in black fog, thin 184 and squared 198, thick 76 and squared 11, a ramp 206, 165, 0 as it closes). The sky is not fogged, by the same choice as Bevy's: it has no distance | `fog` |
| Sky / ambient light | sky colours, ambient colour and intensity, from code | **4 baked presets** + a blend, and since 2026-11-03 **`Renderer::sky`** (`Sky::gradient(zenith, horizon, ground)`, `Sky::uniform`, `with_intensity`), which replaces the preset's sky as what lights the scene — the ambient term around each normal and the reflection along each mirror ray — on **both** shading paths (the forward one had its own baked hemisphere, a sunset, which it now also gives up). Not the background: that is `Camera::clear_color`. Three vec4s appended to `SceneUniforms` (608 → 656 B, light ceiling 1014 → 1013). Measured, a matte and a metal cube with no light at all: preset grey (103 106 113 / 83 86 91), green sky green (31 230 38 / 6 224 7; forward 0 229 0 / 0 251 0), intensity 0 dark; either shader's branch removed fails. **An image since 2026-11-07:** `Renderer::set_environment_map`, an equirectangular HDR that lights the scene, is reflected and stands behind it, in the probes' cube array. A panorama red to +X and blue to −X: behind the scene left 0 0 236, right 234 0 0; a matte ball 129 24 185 and 184 24 132 on its two sides; a mirror ball 3 0 243 and 243 0 0. **On the browser and on a phone since 2026-11-08**, through the cube that path reads its sky from (`env_cube`): the probes' prefilter at the map's own resolution, copied in mip for mip, behind the scene from mip 0. Nişancı with a panorama orange above and green below lit its floor warm and stood green behind it, at 92 fps against 94 without. Probes themselves are still desktop only | `kosucu` |
| Cascaded shadows | configurable | **Reach and split configurable since 2026-11-02** — `Renderer::shadow_settings` (`ShadowSettings::{distance, lambda}`, defaults the old 100 m and λ 0.75), read by both paths through the shared setup; the shaders fade over the last 15 % of whatever range results, since they read it from the splits. Tested through `collect_scene_setup` in both paths: 30 m ends the range at 30 m, λ 0 moves the first split out, and the defaults are bit-identical to the old constants; a setup that ignores the setting fails. **Still constants:** 4 cascades and 3072² texels | `shadow_biases` |
| Level of detail | per-level distances + crossfade | **All of it** — `LodGroup` has had per-level distances on both draw loops, and the row said "one level, one rule" because it measured only the automatic LOD1; `LodGroup::with_crossfade` (2026-11-07) dissolves over a band, by a screen-space pattern two levels split between them, including out to nothing past the last. The automatic LOD1 (`distance > radius × 15`, `LOD_MIN_CORNERS`, generated from a mesh's own indices) stays as it was: it switches hard | `visibility_range` |
| Wireframe | global flag + default colour + per-entity include/exclude/colour | **All of it since 2026-11-07** — `Wireframe`, `NoWireframe`, `WireframeColor` per entity (measured on two spheres: marked only (480, 0) green pixels left/right; global with one out (0, 516); two colours 478 green, 457 red), and the studio viewport honours them and `global`. Before: **2** — `WireframeConfig::global`, all or nothing, and since 2026-11-02 `WireframeConfig::color` (one colour for every line; the wireframe pipeline compiles `shader.wgsl` with `WIREFRAME`, which returns the colour packed into `SceneUniforms::wireframe_color`). Measured on a pale sphere: 0 strongly green pixels with the lit colour, 594 with green; the shader branch removed reads 0.  Before the colour: Measured consequence: the overlay is drawn in a fixed light colour, so on a light material it is nearly invisible (edge energy only ×1.20, 1.17 % of pixels). Also: drawn in the forward pass, skybox/backdrop excluded by design, and **inert on wasm** (`PolygonMode::Line` unsupported there) | `wireframe` |
| Clearcoat | strength + layer roughness + 3 textures | **2 since 2026-11-07** — `clear_coat`, `clear_coat_roughness`, read from a glTF's `KHR_materials_clearcoat` since 2026-11-17 (until then a model's lacquer came in bare; `KHR_materials_anisotropy`'s strength with it, its rotation not), and **its textures are blocked by the texture budget, measured 2026-11-17:** the forward lit pipeline's fragment stage already binds 15 sampled textures of WebGPU's 16 (its layout counts every group's, not only what the shader reads) — the coat and coat-roughness maps as two slots failed validation at 17, and one packed slot (red the coat, green its roughness, glTF's layout) would fill the 16th and leave nothing for any later map; a glTF giving the two in different images would also need them combined on the CPU. **Two slots freed the same day:** two of the 15 were group 0's reflection-probe array and sun cascades, bound on the desktop for the forward-only path alone (the desktop reads both from its own groups); they are the forward-only path's only now, and the desktop's forward lit layout holds 13 — room for 3 more, which `the_forward_lit_layout_has_room_for_material_maps` asks of wgpu itself (it read 1 before), 32 steps each in one half float in the G-buffer. The "near-binary" reading was the tone curve: a highlight at roughness 0.08 saturates it. Measured dim, on a dark surface: 0.2 adds 72, 0.8 adds 217, 0.8 at roughness 0.6 adds 53, forward and deferred within 3. No textures: nothing in the material bind group holds them, and glTF's clearcoat extension is not in the `gltf` crate | `clearcoat` |
| Shadow caster / receiver | per-object cast **and** receive toggles | **both since 2026-11-02**: casting as `ShadowCasting::{On, Off, Only}` — `Only` casts without being drawn, which a plain cast toggle cannot express (and is drawn by no pass since 2026-11-11: the forward pass and six of the editor's loops drew it, so a transparent, unlit or baked-lit `Only` object, and every one in a browser or on a phone, showed — `a_shadow_only_object_is_drawn_by_no_pass`) — and receiving as `MeshRenderer::receives_shadows` (`with_receives_shadows(false)`, an inspector checkbox), which skips the sun's cascades, contact shadows and every local light's shadow on that surface. It rides the instance's `emissive.w` into RT5's alpha for the deferred pass; the forward and baked-lit shaders read it directly. Measured, a cube over a floor: 169 shadow pixels on an opaque floor and 169 on a transparent one disappear when it refuses; the lighting pass ignoring RT5's alpha, the forward shader ignoring the flag, and the batcher never writing it each fail. Casting fractions measured earlier: 1.06 % / 2.07 % / 4.23 % | `shadow_caster_receiver` |
| Baked lighting | lightmap texture + second UV set | **Both since 2026-11-14** — `MaterialMaps::lightmap` (a texture, read linear, with `lightmap_intensity`) read at `Vertex::lightmap_uv`, the second UV set, which glTF's `TEXCOORD_1` now fills (it was dropped at import) and a `MeshData` saves. Its light replaces the ambient and the irradiance volume, on the deferred path (into RT5, the roughness's sign telling the lighting pass), the forward one and `BakedLit` (lightmap × vertex colour) alike; lights still add their direct light and shadows. Measured, a white quad under the sky alone: 103 grey both halves; with a left-red, right-black lightmap, (225, 126, 126) and (9, 10, 12) on both paths and on the forward-only one (`a_lightmap_lights_the_surface_with_what_was_baked`, `a_gltf_models_second_uv_set_is_where_its_lightmap_is_read`). **A baker since 2026-11-14** — `lightmap_bake::LightmapBake`, on the CPU: the sky, emissive meshes (area lights), bounces, and the direct light and shadow of `baked_only` lights (a run-time light's direct light is not baked — it would count twice), path traced over a BVH, seeded per texel so it is bit-identical on any thread count; a texel is irradiance/π, so an open floor under a uniform sky bakes the sky's own colour. A 256² floor, four boxes, a panel and two lights at 128 rays: 0.27 s on 16 threads. From a `World` in one call since the same day: `gizmo::lightmap::bake_lightmaps` bakes every `LightmapReceiver`, writes the PNGs and sets the materials, with everything drawn that casts as occluders (moving bodies left out) and the scene's lights as bounces. UV2 unwrapping since the same day: `lightmap_uv::unwrap` (charts by normal, flattened without overlap, packed at one texel density with padding), which `bake_lightmaps` applies to a `MeshData` receiver that has none. And for models: an entity drawn from a `MeshSource` (a glTF without `TEXCOORD_1`, an OBJ, a primitive) with a `LightmapReceiver` is drawn from a copy the asset loader reads on the CPU and lays out (`AssetManager::receiver_mesh`), by the same rule a bake reads (`receiver_vertices`), so the UVs drawn and baked agree. Nothing about baked light is open. Before: vertex colour via `MaterialType::BakedLit` only | `lightmaps` |
| Irradiance volumes | component + GPU voxel sampling | **wired 2026-08-24** — `deferred_lighting.wgsl` imports `gi_sample` from `irradiance.wgsl` and the baked grid reaches the lighting pass; F2 has the correlation against the CPU path. **Authored since 2026-11-02:** `IrradianceVolume::new(min, max, resolution).with_ambient(..)`, a component (saved in scenes). **Baked from the scene since 2026-11-12:** from each probe the lit scene is drawn six ways, as a reflection probe's faces are, with the sky left out (black background, no environment map, skybox or backdrop — `Renderer::skip_sky`), each face box-filtered to 32² and projected into the probe's spherical harmonics on the GPU (`irradiance_bake.wgsl`), stored as irradiance over π. So it holds light bounced off the scene — a red wall's on the white floor beside it — and neither the sky nor any light's own direct light, both of which the lighting pass adds itself. It was baked from the lights analytically until then: each light's direct light, unshadowed, which the lighting pass then added again on top of the light's own, at `9/4π` of its irradiance against the lit shaders' `1/π` (the coefficients were projected radiance evaluated as it stands), with a falloff of its own, `(1 − d/r)²`, and an ambient read at `1/4π`. Measured (`an_irradiance_volume_holds_the_light_the_scene_bounces`): the floor before a sunlit red wall, mean red − blue −1.95 → 13.21 with the volume; the probe 0.4 m from the wall reads [0.748, 0.101, 0.103] towards it — the wall's own 0.74 — and [0.269, 0.281, 0.286] away; a floor under a lamp alone 155.61 → 157.00. The cosine bands left out read 0.999 by the wall; the sky left in, the lamp's floor 167.44. Baked once — on the first frame, when the volume changes, and on `request_capture()` — not when a light moves: a 4×3×4 volume is 288 renders. One bounce: the volume's previous light is not in its captures. A volume removed takes its bake with it. The forward-only path has them since 2026-12-30 | `irradiance_volumes` |
| Volumetric / god rays | scattering, steps, phase, distance | **All six, since 2026-08-23** — `VolumetricParams::{phase_g, steps, max_distance, sun_scatter, bulb_scatter, shadow_bias}`, one 32-byte uniform uploaded per frame, and the defaults are pixel-identical to the shader literals they replaced. Plus `enabled`. Measured working: 19.55 % of pixels, max 134 | `volumetric_fog` |
| Blend modes | alpha / additive / multiply / premultiplied | **All four since 2026-11-02** — `BlendMode::{Alpha, Additive, Multiply, Premultiplied}` via `Material::with_blend_mode` (and the inspector), saved in `MaterialDesc`. Any mode but `Alpha` makes the material transparent. PBR and unlit routes, both draw paths; baked-lit, water, sky and backdrop keep their own blending. `Multiply` ignores alpha (fixed-function blending cannot weigh a product without a premultiplied output) — fade it toward white. Measured, a half-transparent grey unlit panel over a blue-grey wall (R, G, B at the centre): wall 148.8 186.4 214.1, alpha 197.5 201.8 208.1, additive 236.0 240.1 244.5, multiply 59.1 90.7 128.0, premultiplied 238.7 239.6 241.0; lit additive 241.5 243.0 246.4 (191.0 201.8 220.6 before the forward shader honoured the panel's emissive, the same day). The mode dropped from the batch, the lit variant never chosen, multiply built as additive, and the editor's old single-pipeline transparent loop all fail a test. Fixed on the way: the editor shaded **unlit** transparent batches with the lit shader; it uses the unlit pipeline now, as the game does | `blend_modes` |
| Specular tint | a colour F0 | **The colour since 2026-11-08** (`Material::with_specular_tint`, glTF's `specularColorFactor`), on both paths, in SSR and in the studio. The G-buffer had one spare number, so the tint's luminance goes into RT5's F0 and its hue into RT4, widened from `Rg16Float` to `Rgba16Float` for it (44 → 48 bytes a sample), as `1 −` red and blue over the luminance so that an unwritten target reads white. The forward path reads it from `InstanceRaw::optics`, a new slot, which also took the glass volume back out of the route flag; `CustomMaterial::from_wgsl` now checks a custom shader's instance stride and names both sizes, so the growth cannot pass silently. A red tint on a dark gem under the sky keeps the red and takes green and blue: (121.0, 50.0, 40.1) forward, (121.2, 50.3, 40.3) deferred, against (121.0, 113.2, 67.9) untinted. Before: **the strength since 2026-11-07, not the colour.** `Material::reflectance` / `with_ior` set a non-metal's F0 on both paths and in SSR (none 126, default 176, diamond 302, three channels added, on a dark surface; forward and deferred within 1). A tinted F0 on a non-metal needs three numbers and the G-buffer has one spare: RT5's alpha now holds this, RT4 is two channels, RT2 and RT3 are full. A seventh target for a rare look is separate work and is not done; `metallic` is the coloured F0 we have. A glTF `specularColorFactor` contributes its luminance | `transmission` |
| Transmission / thickness | per-material | **Since 2026-11-07** — `Material::with_transmission`, `with_thickness`, on both paths and in the studio viewport (`crate::transmission`). Screen-space, as Bevy's is at one step: only what is on screen shows through, one pane does not show through another, blended surfaces and particles are drawn after the copy. **Attenuation colour over distance since 2026-11-08** (`Material::with_attenuation(color, distance)`, glTF's `KHR_materials_volume`): through its thickness the light behind keeps `color ^ (thickness / distance)`, worked out per instance on the CPU and carried at 8 bits a channel in the instance's route flag below -0.5, where every reader of the route sees PBR; the per-material uniform is shared by every material on one texture, and growing `InstanceRaw` would have silently broken every custom shader that declares it. A cube behind a pane keeping a quarter of the red per half metre reads 243.5, 215.7 and 137.4 through none, half a metre and one; taking the factor out of the shader fails the test | `transmission` |

Two measured caveats worth keeping:

- ~~**Bloom's radius is not adjustable and is tight.**~~ **Adjustable since 2026-11-02, and wide by
  default since 2026-11-21** (the mip chain, `bloom_scatter` — see the row above). `bloom_3d` had
  measured the halo contributing `+18.9` in the 60–80 px band and **exactly 0.00 beyond 80 px** at
  every intensity, and the old default's taps were one full-frame texel apart, so on a small source its
  halo barely left the source (a ring at 25 px read the same with bloom on and off).
- ~~**The fog knob is not a fog knob.**~~ **Closed 2026-11-02** (this line stayed open until 2026-11-13):
  `Renderer::fog` replaces the preset's fog outright — colour, density, height falloff, base height,
  and since 2026-11-07 its `FogMode` — without touching the preset's sky or mood; see the distance
  fog row above.

---

## C. ECS and API gaps

Small individually; together they are what makes an idiomatic ECS snippet fail to compile.

### C0. The extension points were sealed — open since 2026-11-08

Measured in `ecs_extension_points`, which since 2026-11-08 writes a parameter and a query term of its
own, pipes two systems and runs one outside the schedule. Four traits were sealed and could not be
implemented downstream; three are `unsafe trait`s now, and the fourth is internal:

| Trait | Consequence |
|---|---|
| `SystemParam` | **A primitive parameter can be written downstream since 2026-11-08**: the seal is gone and the trait is `unsafe trait SystemParam`, as in Bevy, with the contract on it. `get_access_info` has to declare everything `fetch` and its value can touch, because an undeclared read can be co-scheduled with a `query_unchecked` writer, and that is a data race even through the safe `World::query`. `crates/gizmo-core/tests/downstream_param.rs`, a separate crate, counts entities through a parameter of its own in a schedule, and its declared read reaches the system. Before: a *primitive* parameter could not be written **downstream**. **Nine** impls (2026-08-24; this line said six and omitted `Commands`, `EventReader` and `EventWriter`, then gained `Local`): `Res<T>`, `ResMut<T>`, `f32` (dt), `Query<Q>`, `Option<P>`, `Commands`, `EventReader<T>`, `EventWriter<T>`, `Local<T>` — plus anything `system_param!` declares, which is a **composite**, so grouping existing parameters no longer needs the seal opened. `Local` is the first primitive added since the seal was written, and it needed the trait to grow a `type State`: `fetch` had no per-system identity, so there was nowhere for a value to live |
| `WorldQuery` | ~~No derived query operand~~ **Closed 2026-11-07:** `query_data!` declares a named one, forwarding every method to the tuple of its fields, as `system_param!` does for parameters. ~~A *primitive* operand cannot be written downstream~~ **Closed 2026-11-08:** `unsafe trait WorldQuery`, as in Bevy, with a five-point contract on it — declare everything touched (through `query::declare_access`), touch nothing else and only in the mode declared, serve every row a fetch is offered, keep `StaticType` your own, never alias two rows' items. `tests/downstream_query.rs`, a separate crate, writes Bevy's `Has<T>` for both storages and runs it in a system. This line said opening it meant making the storage layout public API; it already was — `Archetype::get_column`, `Column`'s pointers and `ComponentSparseSet` were public — and `World::sparse_set(key)` was the one missing door |
| `ReadOnlyQuery` | **Open 2026-11-08**, `unsafe trait`: the promise that no item or slice is mutable |
| `FetchComponent` | Stays sealed, and it is no gap: it is how this crate writes `&T`, `&mut T` and `Option<..>`, and a term of one's own implements `WorldQuery` directly |

~~`run_system`~~ **closed 2026-11-05:** `World::run_system(system)` runs a system once, now, inside
the frame's change window, its `Commands` applied before it returns. ~~`pipe`~~ **closed 2026-11-07:**
`a.pipe(b)` hands what `a` returns to `b`'s first parameter, `In<T>`. What used to be called `pipe`, which handed
nothing over, is `then`. The seal is a
deliberate design choice — the scheduler has to know statically what a parameter touches or
parallel execution is unsound — but the consequence is real: several common patterns cannot be
expressed, only approximated.

**Composite parameters no longer among them (2026-08-23).** `system_param!` declares a struct that
is a single parameter, forwarding `get_access_info` field by field — which is precisely the
information the seal protects, produced mechanically rather than by hand. `sealed::Sealed` became
`#[doc(hidden)] pub` so the macro can name it from the calling crate; implementing it by hand still
compiles and still means writing the access declaration by hand, so the seal means what it meant.
Guarded at the scheduler, not only at the declaration: a composite writing `ResMut<T>` and a plain
`ResMut<T>` writer must land in two batches, and that test goes red — "two writers of the same
resource were put in one batch" — the moment the forwarding is removed. Measured in `system_forms`:
one parameter carrying three, 89 runs, `health 240 · mana 120`. Measured substitutes all work (filtered query 3/3, plain function
`−0.800`, latched system ran exactly 1 time in 120 frames); what is lost is *structure*, not
behaviour.

~~**A knock-on effect:** because `SystemParam` is sealed and `Option<Res<T>>` is not among the four
impls, the common "tolerate a missing resource" parameter does not compile.~~ **CLOSED 2026-08-23.**
`Option<P>` is now a parameter for any `P: SystemParam`, so there are five impls. The seal stays —
this was added inside `gizmo-core` rather than by opening the trait, which is the first item of
`docs/API_DEPTH.md`'s sequence.

Measured in `error_handling`, same missing resource in one frame: `Res<T>` panics, the
`run_if`-guarded system runs **0** times, and `Option<Res<T>>` runs **90** times seeing `None` in
all 90 — so there is now somewhere to put fallback behaviour. Only *absence* becomes `None`; a
borrow conflict still panics, because it is a scheduling bug rather than a state.

### C1. Individual gaps

| Missing | Effect | Measured in |
|---|---|---|
| ~~`Local<T>` system param~~ | **CLOSED 2026-08-24.** Per-system state had to be a world resource, which made it visible to every other system *and to the scheduler*: two systems each keeping their own tally in a `ResMut<T>` declare a write of the same type, so the batcher keeps them apart and they never run in parallel. `Local<T>` declares nothing — measured: two systems holding a `Local<u32>` land in **1** batch, the same two written with a resource land in **2**. The price §E under-counted was real and was paid: `SystemParam` grew a `type State`, `fetch` a third argument, and that reached nine impls, the `system_param!` macro (composites hold their fields' states as a tuple, so a composite may contain a `Local`), the 1..12 `IntoSystem` macros, the 1..6 `IntoCondition` macros, and four call sites outside `gizmo-core`. `fetch_stateless` is the provided method a caller with no state uses, because `&'w mut ()` cannot be conjured from a temporary. One API consequence: a **`pub`** composite now needs its field types at least as public as itself, since `State` names them | `ecs_guide` |
| ~~`On<Remove, T>` / `On<Replace, T>` dispatch~~ | **CLOSED 2026-08-24.** `add_observer` is generic over the marker and the marker comes from the closure's own signature — `add_observer(\|e: On<Remove, Hp>\| …)` — so the ordinary call needs no turbofish and the phase is readable at the registration. The three now **partition** a component's life: a write fires `Insert` **xor** `Replace`, never both and never neither; a detachment fires `Remove`. `Replace` needed a fourth hook list rather than a reuse of `on_set`, because `on_set` fires on the first write too and a hook that is handed only an entity cannot tell the cases apart — the dispatcher can, so it does it once instead of every caller keeping a per-entity ledger. **The gap understated itself in one place:** giving `Remove` a dispatch path turned an internal quirk into a broken promise, because `remove_bundle` fired `on_remove` for a bundle's sparse components and detached its Table components in silence — the same component, removed two ways, answering differently. Fixed in the same change and re-measured in the demo, whose header table had recorded the silence as a fact: five removal paths, **five** hook calls now, four before | `removal_detection`, `observers` |
| ~~Global (non-entity) observers~~ | **CLOSED 2026-08-24.** `World::observe_global` / `trigger_global`, keyed only by the event's own type — the third door, next to `add_observer`'s component type and `observe`'s target entity. Synchronous: the listeners run inside the `trigger_global` call, in registration order, and see the world before it returns. **No `Clone` bound**, unlike the entity path — there is no hierarchy walk, so no second recipient needs a second copy, and the listener takes the event by reference; an event carrying a `String` costs nothing to publish. `Events<T>` remains the right choice when the reaction wants to be a scheduled system, and the docs say so rather than leaving it implied. Demonstrated with two *independent* subscribers that do not know about each other and a publisher that knows about neither: `observers` announces `ChainSettled` when its cascade stops, measured at "26 mines · 8 rings" queued and "26 mines · 1 ring" immediate | `observers` |
| ~~Optional components in a query~~ | **CLOSED 2026-11-02:** `Option<&T>` / `Option<&mut T>` as query operands — every entity the rest of the query matches, `Some` where `T` is present. Before, "the bonus if there is one" was two queries joined by id, or a `borrow::<T>()` a scheduled system cannot make. The access is declared whether or not any entity has `T`, so `Option<Mut<T>>` serialises like a `Mut<T>` writer and `(Mut<T>, Option<&T>)` is the aliasing panic; over sparse storage the per-row presence test is the same one `&T` uses, and chunk iteration is refused. Tested for table and sparse presence, change marking, aliasing and the declared write; removing the presence test or the declaration fails them; Miri-clean (Tree Borrows). `gizmo-ui`'s click signal is its first engine user | `ui_layout` |
| ~~Run conditions on observers~~ | **CLOSED 2026-11-02:** `World::add_observer_if(condition, system)`, with `condition` in the `run_if` shape (`FnMut(&World) -> bool`), so `in_state(..)` and the rest plug in unchanged; asked at every firing, against the world after the write. Only `add_observer` needed it — `observe` and `observe_global` hand their listener `&mut World` already. Tested with `in_state`: quiet in the menu, fires while playing; dropping the gate fails | `observers` |
| ~~A world handle inside observers/hooks~~ | **CLOSED 2026-08-24 — and the row was half wrong when written.** All five *hook* types have taken a `&mut World` all along (`AddHook`, `SetHook`, `ReplaceHook`, `RemoveHook`, `DespawnHook`); what had no world was the *observer* end, and only one of its two forms had no layer to drop down to: a lifecycle observer's `On` is built by a hook that holds a world, so `register_on_add` and its siblings were always the route, but `World::observe`'s listener was handed the `On` and nothing else, with nothing underneath it. It now takes `(&mut World, On<E>)`. The measured consequence is the one the row named, inverted: `observers` runs the same chain both ways and reaches the **same 26 of 70 mines with the same 26 bubbled events** — in **8 frames** through the captured queue, and in **1** when the listener drives it, calling `trigger` from inside the dispatch. Re-entrancy terminates structurally: the notified entity's listeners are owned by the dispatch for the length of the call, so an event sent back at its own target finds nothing, while another entity's listeners run nested. One measurement moved while writing this: the immediate path first reported **73** bubbled rather than 26, because it collected its neighbour list as a snapshot and triggered entries the cascade had already reached — an event bubbles even when its target's listener returns early | `observers` |
| ~~`Visibility` component~~ | **THE ENTRY WAS WRONG, and stale when written.** It said hiding meant `ShadowCasting::Only`, "which still casts a shadow". The engine's hide is `gizmo_core::component::IsHidden`, both draw loops have honoured it since 2026-08-19, and it is a *full* hide — the entity is dropped before it becomes a draw item. Measured 2026-08-24: an `IsHidden` cube gives a frame **0 pixels** different from having no cube in the world, while `ShadowCasting::Only` leaves its shadow, which is what that variant is for. What WAS missing is **inheritance**, and that is the part nobody had written down: both loops asked `contains(entity)` per entity, so hiding a parent left its children drawn — **1 886 of a pair's 2 946** pixels survived. `collect_hidden` walks `Children` down from every marked entity now, shared by both paths, `O(hidden subtree)` so a frame with nothing hidden pays nothing | `infinite_grid` |
| ~~`Transform::forward/right/up/looking_at`~~ | **CLOSED 2026-08-23** — added with two tests (axes orthonormal and right-handed across a full turn of yaw; `looking_at` aims and survives degenerate input). `looking_at` returns the rotation rather than applying it, so it can be blended | `transform` |
| ~~`.chain()`~~ | **CLOSED 2026-11-02.** `(a, b, c).chain()` (`IntoSystemChain`, 2–8 systems, bare or configured, in the prelude) gives each a generated label and an `after` on the previous one; `Schedule::add_chain`, `App::add_update_chain` / `add_system_chain`, and `SystemChain::in_phase`. A system keeps its own labels, so others can still order against it. Generated labels cannot be misspelt — the hand-written per-edge form still can, and an unmatched constraint still **warns and is dropped** rather than failing. Measured: 8 systems touching nothing share **1** batch loose and get **8** chained, in the listed order on every one of 50 runs (dropping the links fails the test); `schedule_internals`, whose chain mode now uses it, shows `ABCDEFGH ×650`, 0 flips, against **78 distinct orderings** in 600 frames unconstrained | `transform`, `schedule_internals` |
| ~~`or_else` for run conditions~~ | **CLOSED 2026-08-24** — `or`, `and` and `not`, on the *typed* path, so the combined condition keeps its access declaration and the system stays parallelisable. That was the whole cost: an OR had to go in one `run_if(\|world\| …)` closure, and an opaque predicate marks the system exclusive. Measured in the test: a typed OR and an unrelated system land in **1** batch, the same OR as a closure gives **2**. Uncovered a second thing — the typed path could not be *called* with a parameter closure at all (`E0283`, and the annotation is unspellable), because `IntoCondition` was missing the second `FnMut` bound `IntoSystem` has always carried. A function *returning* a condition must say `impl IntoCondition<..>`, not `impl FnMut(..)`, for the same reason | `run_conditions` |
| ~~`OnEnter` / `OnExit` state schedules~~ | **CLOSED 2026-11-02 — as hooks, not schedules.** `App::add_state(initial)` (or `gizmo_core::state::add_state`) makes a driven machine: the app loop (`frame::run_fixed_and_update`, both runtimes) runs `state::run_state_drivers` once a frame **before** the fixed and update schedules, so every system of a frame sees one state. `App::on_enter` / `on_exit` take `FnMut(&mut World)` — the world mutably, which a scheduled system can have too since 2026-11-16 (C2). **The initial state is reported** on the first frame, which closes the trap this row measured (0 entities for 120 frames). One switch a frame: a `set` inside a hook lands next frame. Tests: the order exit → scoped despawn → enter, the initial entry exactly once, a hook queueing a switch and adding hooks while the hooks are out of the world, and an update system seeing the new state (and the hook already run) on the frame of the switch. A bare `State` is still undriven, as before; nothing changes for code that does not call `add_state` | `states`, `state_scoped` |
| ~~`DespawnOnExit` / `DespawnOnEnter`~~ | **`DespawnOnExit` CLOSED 2026-11-02** — `DespawnOnExit(S::X)`, despawned with its children when a driven machine leaves `X`, between that state's `on_exit` and the next one's `on_enter` (in the prelude). **`DespawnOnEnter` closed 2026-11-07:** despawned, with its children, when `X` is entered, ahead of `X`'s `on_enter`. The hand-built version `state_scoped` measured leak-free stays in that demo as the record of what this replaced | `state_scoped` |
| ~~`EventMutator`~~ | **CLOSED 2026-11-02:** `EventMutator<T>` (and `Events::iter_mut`) changes the readable batch in place, before the readers ordered after it. Its access is a resource write, so it never shares a batch with a reader or writer of `T`; which side of it a reader lands on is ordering (`.chain()`). Tested with a damage clamp read back by a chained reader, `[40, 250] → [40, 100]`; pointing it at the write buffer instead fails | `events` |
| `iter_combinations` | **Present, both forms, for any `K`.** `iter_combinations::<K>()` yields `[Item; K]`. `iter_combinations_mut` is lending since 2026-11-06, `while let Some([a, b]) = c.fetch_next()`: as an `Iterator` it could hand out two live `&mut` to one row in safe code, and that form is gone along with its `unsafe`. | `iter_combinations` |
| ~~Entity generations in `Children`~~ | **CLOSED 2026-11-06.** `Parent` and `Children` hold whole `Entity` values, not raw ids, so a link to a dead entity stays a link to the dead entity whoever gets its id next. Every walker in the workspace checks `is_alive` (`Query::live` for a system with no `World`). Before it, a list written directly, or a handle kept past a despawn, could hide, move or despawn a stranger on the recycled id: `collect_hidden` hid one. Scene files still store plain ids on `parent_id`, which load remaps | `hierarchy` |
| ~~A typed single-entity reader on `World`~~ | **CLOSED 2026-11-02:** `World::get::<T>(entity) -> Option<&T>`, either storage. It checks the generation, so a stale handle whose id was recycled reads `None`, not the new entity's value — the case a raw-id `borrow::<T>().get(id)` gets wrong. Read-only on purpose: a write must mark the change for `Changed<T>`, which `query_mut` does and a raw `&mut T` could not. A lifecycle hook reads the value it fired for with it (tested: `11`); removing the liveness check fails the stale-handle test; Miri-clean under the CI flags | `component_hooks` |
| ~~`Entity` from a query~~ | **CLOSED 2026-11-06:** `Entity` is a query term, `Query<(Entity, &T)>`, and `iter()` yields only the item. Before that, 2026-11-02: `Query::entity(id) -> Option<Entity>`, the generation-checked lookup through the world the query already holds, so a scheduled system turns an id into a handle for `Commands` without ever having `&World`. Safe in parallel: it reads the allocator under its lock, as `Commands` itself does. Queries still *yield* raw `u32` ids. Tested on a recycled id (generation ≠ 0) despawned through `Commands` from a system; forging `Entity::new(id, 0)` instead fails it | `state_scoped`, `entity_disabling` |
| ~~A clear/sky colour setting~~ | **CLOSED 2026-11-02:** `Camera::clear_color` (`with_clear_color`, an inspector colour), per camera so split screen can differ. The deferred pass writes it where no geometry landed, the forward-only pipeline clears to it, and the editor's game view uses the game camera's; `None` keeps each path's own (deferred dark grey, forward light blue). It rides `SceneUniforms`' old `_align_pad`, now `clear_color`, so no offset moved. Tested: a red background reads (167, 0, 0) at a corner with the cube still drawn over it. **Building it found a defect:** the G-buffer's position target was cleared with `Color::BLACK`, whose alpha is 1, so the "no geometry" flag every reader tests (`w < 0.5`) was never set — sky pixels were lit as a surface at the camera, and the volumetric pass gave every sky ray zero length. Cleared to `TRANSPARENT` now; see CHANGELOG | `fog` |
| `AlphaToCoverage` | No MSAA to spread alpha across | `transparency_3d` |
| Binding a normal / MR / emissive / AO map | **Open since 2026-08-23** (opened to the public surface, that is) — `AssetManager::material()` is a builder over the seven-entry material bind group, every slot optional with a neutral default (base colour and sampler included), so `material().normal(&view).build(..)` is a complete material. `params` is nameable too. Before it, `assemble_material_bind_group` was `pub(crate)` and the public surface gave base colour only, with the glTF loader as the sole route to the other four. Cost measured then and now: the same height field as geometry is 55 296 verts at shading σ 39.27; as a normal map it is **6 verts at σ 38.98**, 99.3 % of the variation for 1/9216 of the geometry **As data since 2026-11-13:** `Material::maps` names each by path, a scene saves them, the inspector sets them, and a change rebuilds the bind group (`material_sync::rebind_changed_materials`). **glTF materials too, the same day:** each image of a model is named `gltf:<file>#<image>` (`gltf_image_key`), so a glTF material's base colour and maps are data like any other, resolved from the model — imported again if this run has not read it. That fixed more than the editing: a model dragged into the editor saved with no `MeshSource` and its texture as `gltf_tex_base_0`, so it reopened with no geometry and, had there been any, white (`a_textured_gltf_model_keeps_its_geometry_and_its_texture…`). An animated, skinned model keeps its skeleton, its clips and where it was in them (`gltf_model`, same day). Its sampler's wrap and filter settings are data as well (`MaterialMaps::wrap_u` …, same day), which found the builder's shared default sampler reading nearest; it reads linear and mipmapped now. | `parallax_mapping` |
| A user post-pass that reads the frame | A game adds its own full-screen pass with `RenderWorld::with_pass` (2026-11-10; it was a raw `set_render` hook, which took the frame off the render thread) — measured on the hook: 38.67 % of pixels, and the untouched rows stay bit-identical, so `LoadOp::Load` preserves the engine's frame. The *surface* has no `TEXTURE_BINDING`, so a pass cannot sample the finished picture; it can sample `PostProcessState::hdr_texture` (`TEXTURE_BINDING | COPY_SRC`, texture, view and bind group public), the frame **before** the post chain — so a user radial blur or bloom is writable through it, and a pass that wants the graded, tone-mapped picture (a user FXAA after the engine's) is not. The compute reduction this row named as missing exists since 2026-08-24 (`LuminanceReduce`), and `renderer.auto_exposure` feeds it to the composite with no readback (2026-11-01) | `post_processing`, `auto_exposure` |
| ~~Fallible system params~~ | **CLOSED — and the row was stale when re-read on 2026-11-03.** `Option<P>` has been a system parameter since 2026-08-23 (`027d0ef9`): `Option<Res<T>>`, `Option<ResMut<T>>`, `Option<Query<Q>>` read `None` for an absent resource and the system still runs, which is the `else` branch this row said was missing. Only absence becomes `None`; a borrow conflict still panics, because it is a scheduling bug. Without the `Option` a missing parameter still panics by design. The neighbouring single-entity case closed the same day: `Query::single` / `single_mut` return the one match or `QuerySingleError::{NoEntities, MultipleEntities}` | `fallible_params`, `error_handling` |
| ~~Systems returning `Result`, `?`, an error handler~~ | **CLOSED 2026-11-02.** A system function may return `()` or `Result<(), E: Display>` (`SystemOutput`), so `?` works in its body. An `Err` goes to the world's `SystemErrorHandler` resource — a plain `fn(system, error)`, read without synchronisation by systems in parallel, so it has no state to race on — and by default to one `tracing::error!` naming the system; the system runs again next frame. Every system form takes it (0–12 parameters, closures included), and every existing system still compiles unchanged — the whole workspace and its demos built on the first try. Tested: `Ok` reaches no handler, an `Err` reaches it every frame with the system's name and the message, the default does not panic; dropping the forwarding fails the test. Run conditions still return `bool` | `error_handling` |
| ~~Default query filters~~ | **CLOSED 2026-08-24.** `World::default_query_filters_mut().add::<T>()`, and an entity carrying `T` is invisible to every query a system **declares as a parameter**. The hatch is the `IgnoreDefaultFilters` operand, in the signature. **The pricing was wrong twice, in opposite directions.** It predicted "seven entry points, each needing an opt-out": there are seventeen public `Query` methods and they all read one archetype list, so the filter is one predicate applied at construction — nothing per row, `has_row_filter` untouched, chunk iteration intact, and `entity_count`/`len` become exact rather than over-counts. But it also missed the only hard question, *which constructor*, and the first answer was **wrong**: filtering `World::query_unchecked` looked like "the system path" (the parameter impl goes through it) and is in fact the engine's mutable-from-shared hatch — **98 sites in 37 files, nine of them editor panels and seven of those the inspector**. Review traced four consequences before it shipped: the inspector went blank for a disabled entity with no UI left to re-enable it; transform propagation froze whole subtrees, stranding *enabled* descendants; `sync_bodies` **destroyed** a disabled rigid body rather than pausing it, leaving joints dangling and rollback snapshots invalid; and netcode captured unfiltered while restoring filtered, i.e. a desync. The boundary is therefore the parameter itself — `SystemParam for Query`'s fetch, one function — covering the **44** demo files and **3** engine files that declare a `Query` parameter. **Named limitation:** disabling hides an entity from *your systems*; it does not pause physics, transform propagation, audio or rollback, all of which read the world directly, and the four consequences above are why they must keep doing so | `entity_disabling` |
| ~~Custom relationships~~ | **CLOSED 2026-11-07.** `relationship!(struct Likes -> LikedBy;)` declares both sides as immutable components; `World::register_relationship` keeps the reverse index through insert, overwrite, remove, despawn and clone, and `OnTargetDespawn` says whether a target takes its sources with it. | `crates/gizmo-core/src/relationship.rs` |
| ~~Observer propagation control~~ (cancel) | **CLOSED 2026-08-24.** `World::stop_propagation()` from inside a listener ends the walk once that listener returns. This row had already diagnosed itself correctly — *"what is missing is not access but a return channel"* — and the fix is that diagnosis taken literally: handing the listener a `&mut World` earlier the same day **was** the channel, so the listener's return type never changed. Measured on the same five-link chain the row was written from: `[4, 3, 2, 1, 0]` with **2** links visited after a listener tries to veto, and `[4, 3, 2]` with **0** when it can. The remaining listeners on the vetoing entity still run — the flag is read once that entity is finished, not between its listeners — and `trigger` saves and restores the flag around its own walk, so a nested dispatch cancelling itself cannot truncate the walk that called it. Both halves of that save/restore are load-bearing and a different test catches each. **The row's other half closed 2026-11-10:** the walk's *path* was always the `Parent` chain; `EntityEvent::propagate_to(&World, from) -> Option<Entity>` names the next entity, the `Parent` chain by default, so an event bubbles along any relation — an item to the bag holding it, a custom relationship's target — with the walk's guarantees (a dead entity, a veto, a cycle) unchanged on whatever path it draws (`an_event_bubbles_along_the_path_it_names`). The walk lost its `unsafe` parent read with it | `observer_propagation` |

### C2. A system that holds `&mut World` — **closed 2026-11-16**

It said: `System::run` receives `&World`, never `&mut World`, and `.exclusive()` does not change that —
it only guarantees the system runs alone in its batch. **No scheduled system could hold `&mut World`**,
so anything that needed one (despawning what a query found, running a stored closure) lived in the
app-level `set_update` hook, and the engine's own `LifetimeSystem` reached its components through
two `unsafe` `query_unchecked` views and queued its despawns as commands — doing nothing in a world
without a `CommandQueue`.

Now `fn(world: &mut World)` and `fn(world: &mut World, dt: f32)` are systems — **exclusive systems**,
as in Bevy. `System` has two provided methods, `takes_world_mut` and `run_mut`; such a system
declares `is_exclusive`, so the batcher gives it a batch of its own, and the schedule calls `run_mut`
with the world after the commands of every batch before it have been applied. Run conditions, `then`,
a boxed system and `World::run_system` carry it through; a `Result` it returns goes to the error
handler. Measured in `gizmo_core::system::schedule::exclusive_systems`: a system spawning three
entities by command, an exclusive one despawning them and inserting a resource, and a third reading
that resource, in one run in chain order. `LifetimeSystem` is one now — no `unsafe`, no
`CommandQueue` — and `state_scoped`'s cleanup moved from `set_update` into the schedule.

### C2b. `Changed` and `Added` lost writes — **closed 2026-11-07**

One tick per schedule run with a strict `>` meant a system saw nothing written after it in that run, by commands after it, or between
runs. `auto_collider` had written this down as a trap to work around. A `Query` parameter now keeps the tick its system last ran at and
the tick moves between batches, so every system sees every write once: tested with readers on both sides of a writer, with commands,
and with a write between runs. A query built from the world (`impl System`, hooks) still reads the schedule's window.

### C3. Component hooks reach every write — **closed 2026-11-07**

`register_on_add` / `on_set` / `on_replace` / `on_remove`, plus a global despawn hook. Every path now fires them:

| path | add | set | replace | remove | despawn |
|---|---|---|---|---|---|
| `spawn_bundle` | 1 | 1 | 0 | 0 | 0 |
| `add_component` (new) | 1 | 1 | 0 | 0 | 0 |
| `add_component` (overwrite) | 0 | 1 | 1 | 0 | 0 |
| `remove_component` | 0 | 0 | 0 | 1 | 0 |
| `add_bundle` (all-Table) | 1 | 1 | 0 | 0 | 0 |
| `remove_bundle` (Table) | 0 | 0 | 0 | 1 | 0 |
| `insert_batch` (3) | 3 | 3 | 0 | 0 | 0 |
| `remove_batch` (3) | 0 | 0 | 0 | 3 | 0 |
| `spawn_batch` (4) | 4 | 4 | 0 | 0 | 0 |
| `clone_entity` (3) | 3 | 3 | 0 | 0 | 0 |
| `despawn` | 0 | 0 | 0 | 1 | 1 |

`add_bundle`, `spawn_batch` and `clone_entity` wrote columns directly and fired nothing, or once for four entities,
which made an index kept by hooks a guess: `relationships` measured 10 links and 7 in its index. They now take the
per-component route for a type with hooks and keep their fast path for one without, so a type nothing listens to
pays nothing. The one write hooks cannot hear is through `&mut T`; `impl_component!(T; immutable)` makes that a compile
error, and `relationship!` is the index, kept by the engine.

### C4. No custom executor or stepping — but phases of your own now exist

Measured in `schedule_internals`. **Closed 2026-11-07:** `Schedule::set_executor(ExecutorKind::Sequential)` runs a batch one
system at a time in added order, and a `Stepping` resource holds every schedule for a frame or a system at a time, keeping its
change-detection window. A wholly custom executor is still not a thing a game can write. There is
~~also **no `Startup` phase**~~ **closed 2026-11-07:** `add_startup_system` runs an ordinary system once, after the initial state's
`on_enter` and before the first fixed step, on every app loop.

**Closed (2026-08-23): `Phase::User(u16)`.** `Phase` used to be a sealed 5-variant enum, which is
what made "a schedule phase of its own" a locked door. It now carries a *position* on the scale the
built-ins sit on — `PreUpdate`=1000 … `Render`=5000 — so `User(3500)` means "after physics settles,
before transforms propagate", and `User(5001)` means after `Render`, which nothing could express
before. `Ord` is hand-written over `Phase::position()`; a derived one would sort every `User` behind
every built-in and the whole point would be lost. Measured in `schedule_internals` over 600 frames:
ten probes, expected sequence `0P1U2F3O4R`, **599 frames held it, 0 deviated** — and the system that
reads the sequence is itself in `User(5001)`.

Two things that *do* work with no engine support at all: a **closure** as a system (measured
carrying state across 89 calls, 7 → 96 characters) and a **generic** system registered per type
(`report_pool::<Health>` and `::<Mana>` both counting correctly).

**In-batch order is genuinely nondeterministic** — for what the access declaration does not
cover. Batch *layout* is deterministic — insertion order is the documented tie-break — but a batch
runs concurrently under rayon. ~~Two systems taking `Commands` declare only a *read* of the queue,
so they can share a batch and enqueue in non-reproducible order.~~ **Closed 2026-11-14:** `Commands`
declares a write of the queue and the id allocator, so two such systems never share a batch, and
commands and spawned ids keep the schedule's order (`spawns_from_many_systems_get_the_same_ids_every_run`:
eight spawning systems gave other ids on the second of 200 runs before, the same on all 200 after).
The measurement below was of systems pushing into the queue, before that change. Measured over 600 frames: **78 distinct orderings** in one run, **54** in
another; the insertion order appeared barely half the time.

> **Measurement note, kept because it is the more useful half.** The first attempt used *two*
> unconstrained systems and got 600/600 identical across two runs. That was not evidence of a
> guarantee: rayon does not bother splitting a two-element slice, so both ran on the calling
> thread. Eight writers exposed it immediately. "I measured it and it did not vary" is not
> "it cannot vary".

### C9. What a finished game reached for (2026-11-01, `kule_yikici`)

The demos test one capability each; `demo/src/bin/kule_yikici.rs` is a small **complete** game —
a catapult, a tower of crates on real rigid bodies, five shots, win/lose, restart, a HUD — built
on the sprite path and the post-tonemap overlay the same day. It works: the tower stands at rest
(400 frames, no drift visible), collapses plausibly under a hit, and the HUD counts what fell.
What it had to build for itself, each recorded in the file's header:

- ~~**No 2D collision shapes.**~~ **Closed 2026-11-01, as shapes rather than a second solver.**
  Boxes were 3D `Collider::box_collider`s with depth 1, the stone a 3D sphere, kept on the plane
  by hand-written axis locks. Now: `RigidBody::planar_xy()` for the locks, and
  `Collider::{polygon_2d, polyline_2d, circle_2d, rect_2d}` build the shapes a 2D game asks for
  (ramps, wedges, hilly ground) from points in the plane, extruded along Z. A separate 2D solver
  was considered and **not** built: it would be a second physics engine beside a deterministic
  one, with its own contract to keep, and 2D bodies could not touch 3D ones. Writing the
  `planar_xy` test also found that the locks leaked through two position paths — fixed the same
  day (CHANGELOG, "Axis locks leaked…").
- ~~**A sprite and its collider are sized separately.**~~ **Closed 2026-11-01.** Nothing linked
  `Sprite::size` to the collider's half-extents, so the game's `spawn_box` derived both from one
  number. `gizmo::physics::sprite_collider(&sprite, depth)` (and `sprite_collider_scaled` for an
  entity with a `Transform::scale`, which the renderer applies and the physics does not) derives
  the box from the sprite — size and anchor; the game uses it.
- ~~**No level-reset helper.**~~ **Not a gap — a discoverability miss (2026-11-01).** The game
  wrote a despawn loop over a `Level` marker by hand; `World::despawn_all_with::<C>()` already did
  exactly that, with a doc example naming this very case. The game now calls it.
- ~~**No fixed-step driver for a game that owns its camera.**~~ **Closed 2026-11-01.**
  `simple_scene_update` steps physics but also flies the camera with WASD/mouse, so a game with a
  fixed camera could not use it, and the accumulator lived in the game (`FIXED_DT`, `MAX_STEPS`).
  `gizmo::simple::FixedPhysics` is that accumulator (fixed step, per-call ceiling, `alpha`,
  `reset`) and `gizmo::simple::sync_transforms` is `simple_scene_update`'s last job on its own;
  the game uses both.
- ~~**An orthographic camera does not fit the window's shape.**~~ **Closed 2026-11-01.**
  `Orthographic { height }` fixes the vertical extent; in a portrait window (948×1028, measured)
  the visible width was ±7.4 units and the catapult at x = −11 was off screen, so the game
  recomputed the height from the aspect ratio every frame. `ProjectionMode::OrthographicFit
  { width, height }` now shows at least that box in any window shape, and
  `ProjectionMode::view_extent(aspect)` says what is actually visible; the game uses both.

### C10. The second game: a 3D one (2026-11-02, `kristal_avcisi`)

`demo/src/bin/kristal_avcisi.rs` is the 3D counterpart to C9: a top-down arena, a player sphere,
emissive additive crystals, hunters that chase, three lives and a clock, and Menu → Playing → Over
on the driven state machine with `DespawnOnExit`. It works on the first build; what it ran into:

- ~~**Screen text is absolute window pixels.**~~ **Closed 2026-11-02.** The menu title was authored
  at `(640, 240)` — the middle of the 1280×720 the game asks for. A tiling window manager opened it
  at 472×492 and the title was off screen: the first screenshot had **no text at all**. `text.rs`
  and `kule_yikici` had both worked around the same thing by rewriting `TextSpace::Screen` from
  `WindowInfo` every frame. `Text::pinned(.., anchor, offset)` / `TextSpace::Pinned { offset }`
  pins the text's anchor to the **same** point of the window (centre, a corner, an edge's middle)
  plus a pixel offset, and follows resizes. `Text::pinned_at(.., at, offset)` pins to any
  fraction of the window (`kule_yikici`'s banner at 30 % of the height); `TextSpace::Pinned` is
  `{ at, offset }`. Both workarounds are gone — `text.rs` lost its `reposition` system entirely.
- ~~**No deferred bundle spawn.**~~ **Closed 2026-11-02.** `World::spawn_bundle` had no `Commands`
  twin, so the system that spawns a hunter wrote seven `insert`s where the enter hook wrote one
  tuple — and each `insert` moves the entity to another archetype. `Commands::spawn_bundle` and
  `EntityCommands::insert_bundle` queue one command that spawns and fills in one move; the game's
  hook and system now share one `hunter(..)` bundle.
- ~~**`on_enter` hooks see no GPU.**~~ **Half a discoverability miss, half a real gap — closed
  2026-11-02.** A hook takes `&mut World` and a mesh needs the `Device`, so the first version
  built everything in setup and kept it in a `Kit` resource. The GPU-free path already existed:
  `MeshSource("sphere")` is a key the asset loader uploads, and `MaterialDesc` is a material the
  draw pass resolves, both the next frame. What made it unusable: `MaterialDesc` had **no
  constructor and no builders** (thirteen fields by hand), neither was in the prelude, and the
  loader uploaded a **separate** mesh for every `"sphere"` entity — `garbage_collect` even kept a
  `primitive/` cache prefix alive that nothing ever filled. Now `MaterialDesc::new()` carries every
  `with_*` builder `Material` has (one macro expanded on both, and `Material::new` is
  `MaterialDesc::default()` over a bind group), `AssetManager::primitive_mesh` uploads each
  primitive key once, and both types are in the prelude. A GPU test draws an entity spawned with
  only `MeshSource` + `MaterialDesc` + `MeshRenderer`; the game's `Kit` is gone. **Geometry made in
  code closed the same day:** `MeshData` — an extrusion, a sweep, a sphere of any radius, a terrain
  chunk — is a triangle list the loader uploads like a `MeshSource`, clones sharing one upload
  (GPU-tested: drawn after the loader, not before; clones share a buffer; collection drops
  unused uploads). The game's crystals are an extruded star built in its enter hook.
- ~~**A tuple is not a system parameter.**~~ **Closed 2026-11-02.** The game wrote
  `(time, state): (Res<Time>, Res<State<Screen>>)` — what a Bevy user writes first, and the way
  past the nine-parameter limit — and it did not compile; the only grouping was the named
  `system_param!` struct. Tuples of two to eight parameters, nested freely, are now parameters:
  the state is the tuple of the members' states (a `Local` inside keeps its value) and the access
  declaration is forwarded member by member, so a write inside a tuple still serialises against a
  reader — tested, and an emptied declaration fails it.
- ~~**No sound without sound files.**~~ **Closed 2026-11-02.** `AudioManager` played files or a
  file's bytes and nothing else, the repository carries no audio assets, and the only WAV encoder
  in it was a test helper — so the first version of the game was silent. `gizmo_audio::synth`:
  `wav_from_samples` (16-bit mono PCM, clamped, NaN as silence), `AudioManager::load_samples` for
  generated PCM, and `Blip` — one oscillator (sine, square, triangle, saw, seeded noise), an
  exponential pitch slide, an attack and a linear decay to silence. Generated sound goes through
  the same decoder as a file; a test decodes the encoder's output with rodio and compares it
  sample for sample. The game makes its four effects this way.
- ~~**No RNG.**~~ **Closed 2026-11-02.** The game carried a four-line xorshift, as did
  `spotlight`, `parallel_query`, `change_detection` and the particle emitter; `showcase`,
  `rpg_demo` and `hill_climb` used `rand` directly. `gizmo_math::Rng` (in the prelude) is a seeded
  SplitMix64 — `range(a..b)` over `f32` and the integer types, `bool`, `chance`, `pick`,
  `shuffle`, `unit_vec2/3`, `in_unit_sphere`, `in_box`, `fork`, `with_stream(seed, stream)` — and
  an ordinary value, so a game keeps it in a resource. The xorshifts are gone. The first draft
  also had `f64` ranges, and every converted call site failed to compile: two float impls make
  `range(-5.0..5.0)` fall back to `f64`. `f64` ranges were dropped and a test pins the inference.
- ~~**No way to colour the whole screen.**~~ **Closed 2026-11-02.** A hit flash or a fade to black
  between levels meant a window-sized UI node faded by hand — `ColorTween` drives sprites, text and
  materials but not a UI background, and a node sits on one layer, not above all of them.
  `gizmo::renderer::screen_fade::ScreenFade` (a resource): `fade_out` / `fade_in` / `fade_to`,
  `flash(color, alpha, secs)`, `just_finished` for the frame to swap a level behind black. Both
  draw paths advance it on the **real** frame time (a fade into a pause menu does not freeze) and
  paint it as one rect on the highest overlay layer. GPU-tested over a red box on `ZIndex(1000)`:
  covered at full alpha, unchanged when clear, half-way at half; painting it on layer 0 or not at
  all fails it. `kristal_avcisi` flashes red when the player is caught.

### C11. The third game: physics at the centre (2026-11-02, `lobut`)

`demo/src/bin/lobut.rs` is a bowling game on real rigid bodies — ten cylinder pins, a CCD ball,
two rolls a frame, collision events for sound. Its first run had every body in free fall from
frame one. What it found:

- ~~**A `RigidBody` without a `Velocity` was not simulated, silently.**~~ **Closed 2026-11-02.**
  The ECS bridge gathered `(RigidBody, Transform, Velocity)`, so a floor written as
  `RigidBody::new_static()` + a collider — no velocity, a floor does not move — was not in the
  world, with no warning. A static body now joins the step with zero velocity; a moving one is
  given a `Velocity` through the command queue and simulated from the next frame. Scenes whose
  bodies all carry one take neither branch. Tested both ways; removing the branch fails both.
- ~~**Inertia was a placeholder unless set by hand.**~~ **Closed 2026-11-02.** `RigidBody::new`
  stores `(1,1,1)` and the documented rule was "call `update_inertia_from_collider`" — 28 of the
  36 `RigidBody::new` calls in `demo/` did not. A 20 cm ball turned ten times too hard, never
  rolled, and lost 80 % of its speed to friction in 1.5 s. The ECS step now replaces the
  placeholder (`RigidBody::UNSET_INERTIA`) with the collider's tensor the first time and writes
  it back; an inertia set by hand is kept. Measured: the ball settles into rolling at 6.77 m/s,
  the textbook 5/7 × 9.52 = 6.80. Bodies added to a `PhysicsWorld` directly (the
  `headless_stress_test` tower) are unchanged.
- ~~**No cylinder primitive.**~~ **Closed 2026-11-02.** `MeshSource("cylinder")` and `"cone"`,
  sized like their colliders (radius 1, half-height 1); `AssetManager::PRIMITIVE_MESH_KEYS` is
  the one list of primitive keys — the studio's missing-asset check kept a second copy of five.
- ~~**`with_simple_scene` overwrote a `PhysicsWorld` inserted during setup**~~, so a game could
  not set gravity there. **Closed 2026-11-02:** the default is inserted only when the setup did
  not insert one; tested with a Moon-gravity world, and an unconditional insert fails it.
- *Not a gap:* `EventReader::iter` is Bevy's `read`, with the same one-frame semantics.
- ~~**A moving platform did not carry the character on it.**~~ **Closed 2026-11-02** (found
  reading `platformer.rs` while choosing the next game). The character controller saw a snapshot
  of transforms and colliders with no velocities, so a platform moving sideways or turning slid
  out from under its passenger. `character_controller_system` now finds each grounded
  character's floor with the step's own ray and moves the character by the floor's `Velocity` at
  the contact point (`v + ω × r`) before the step. Vertical motion was already followed by the
  ground snap — measured, the lift test passes without the carry — and the carry is pinned not to
  add to it. A platform carries only through its `Velocity`; moved by `Transform` alone it has no
  motion to give.

### C12. The fourth game: AI, UI and the mouse (2026-11-02, `kale`)

`demo/src/bin/kale.rs` is a tower defence: enemies path-find across a grid (`NavAgent` on a
`NavGrid` the game builds), towers are placed with the mouse and are walls the enemies re-route
around (a tower that would close the path is refused), and a `gizmo-ui` button starts each wave.
None of the earlier games touched `gizmo-ai`, `gizmo-ui` or picking. What it found:

- ~~**No world point under the cursor.**~~ **Closed 2026-11-02.** `Camera::screen_to_ray` wants
  the window size, the camera's world position and the cursor, each from a different place, and
  `Ray` had no plane intersection: fifteen lines in the game. `gizmo::pointer::cursor_ray(world)`
  and `cursor_on_plane(world, point, normal)` — in split screen through the camera whose viewport
  is under the cursor, at that rectangle's aspect — and `Ray::intersect_plane`. Tested at two
  window sizes, by direction, above the horizon and in split screen; casting through the whole
  window instead of the viewport fails the last.
- ~~**No "is the cursor over the UI".**~~ **Closed 2026-11-02.** The obvious answer — the buttons'
  `Interaction` — is wrong: a click on the empty part of the game's button bar placed a tower on
  the ground underneath. `gizmo::ui::pointer_over_ui(world)` tests every `Node`.
- ~~**No click event; no optional query component.**~~ Both closed the same day for this game
  (`Clicked`, `Option<&T>`/`Option<Mut<T>>` — §C1).
- ~~**No particles in any `SimpleApp` game; no bursts anywhere.**~~ **Closed 2026-11-02.** The
  simple scene's render closure set `gpu_particles`, `ssr`, `ssgi`, `gpu_physics` and `gpu_fluid`
  to `None` **every frame** — so `ParticleEmitter` emitted nothing in every `SimpleApp` game, and a
  game that turned SSR on in its setup had it turned off again a frame later. The particle system
  was switched off because it dispatches and draws its whole ring (100 000) every frame, alive or
  not; it now skips both while nothing it ever spawned can still be alive
  (`GpuParticleSystem::is_idle`), so idle costs nothing and it stays on. The simple scene sets
  its other defaults once, before the game's setup, which may undo them. An emitter only streamed
  at `spawn_rate`; `ParticleEmitter::one_shot(n)` / `burst(n)` put `n` out at once (capped at
  4096), and the rule lives in one function (`gizmo::systems::render::emit`) that the studio now
  calls instead of its own copy of the loop. Tested: the clock (idle before any spawn, busy while
  anything spawned lives, idle after), a GPU test going busy → idle as an emitter is removed, the
  burst arithmetic, and a source guard on the simple scene's render closure. `kale` sparks on
  hits and bursts on kills.
- ~~**A grid change did not make agents replan.**~~ **Closed 2026-11-02.** They picked it up at
  their next recalculation (0.5 s by default) and walked into the new wall until then, so the
  game cleared every agent's path by hand. `NavGrid` now keeps a revision —
  `add_obstacle_world`, `remove_obstacle_world`, a physics rebuild and `mark_changed` (for direct
  writes to `obstacles`) bump it — and the navigation system replans every agent on the frame it
  changes. Tested with a wall dropped on an agent's route inside its replan interval; ignoring the
  revision fails it.

### C13. The fifth game: first person (2026-11-02, `poligon`)

`demo/src/bin/poligon.rs` is a first-person shooting range: mouse-look on a `CharacterController`,
a physics ray from the centre of the view, an impulse on what it hits, crate stacks to knock off
their pedestals. What it found:

- ~~**The cursor could not be held.**~~ **Closed 2026-11-02.** Nothing in the engine called
  `set_cursor_grab` or `set_cursor_visible`, so a mouse-look game's cursor left the window and
  sat over the scene. `gizmo::core::window::CursorOptions` (`mouse_look()`, `free()`,
  `with_grab`/`with_visible`) is a resource the windowed app applies to the window on the frame it
  changes; `Locked` falls back to `Confined` where the platform cannot lock (X11). Look itself
  already came from raw device motion. *Not covered by a test* — applying it needs a window;
  checked by hand on Linux the same day (cursor held and hidden, Esc releases and re-locks).
- ~~**No way to push an ECS body.**~~ **Closed 2026-11-02.** The impulse formula lived in
  `Integrator`, which the facade does not export, the three components had to be borrowed by hand
  and a sleeping body woken. `gizmo::physics::apply_impulse(world, id, impulse, point)` takes the
  id a raycast hit names; tested through the centre (pure linear), off it (spin), on a sleeper
  (woken) and refusing a static body and a missing entity.
- ~~**No screen shake.**~~ **Closed 2026-11-02.** A game that shook its own camera shook its aim ray
  and its look angles with it, and had to undo the offset itself — exactly, or the camera drifted.
  `CameraShake` (on the camera; in the prelude): `add(trauma)`, a smooth noise scaled by trauma²
  across the view (right/up offset, yaw, pitch), worn off at `decay` per second on the animation
  clock. Since 2026-11-09 (A8 stage 2) the camera is never moved at all: `advance_camera_shakes`
  runs with the frame clocks, and both draw paths build their view through `shake_view`, which
  returns a shaken copy of the camera and its position and writes nothing (it used to apply the
  shake to `Transform`/`Camera` and undo it after the draw). Tested: capped trauma and wear-off,
  trauma² bounded and continuous, the camera bit-identical through fifty shaken frames, no motion
  along the look axis; `render_parity` requires the clock and the view in both paths. `poligon` kicks on every
  shot and hit.

### C14. The sixth game: things that move smoothly (2026-11-02, `kaydirmaca`)

`demo/src/bin/kaydirmaca.rs` is a 4 × 4 sliding-tile puzzle: click a tile beside the gap and it
slides into it. The engine had **no tween and no easing** — a game wanting "there in 0.15 s,
slowing down" kept its own start, duration, clock and curve per moving thing.

- ~~**No tweens.**~~ **Closed 2026-11-02.** `Tween` (`to_position` / `to_rotation` /
  `to_scale` / `to_transform`, `and_*` to combine, `Repeat::{Once, Loop, PingPong}`) and `Ease`
  (eleven curves, every one 0→1, `OutBack`/`OutElastic` overshooting), in `gizmo-animation`,
  re-exported as `gizmo::renderer::tween` and in the prelude. The start is taken from the entity
  the first frame, so replacing a running tween starts from where it got to. The frame driver
  advances them on the animation clock (pause and time scale apply) **before** transform
  propagation, in both draw paths — `render_parity` now lists `tween_system(` among the drivers
  both must run. Tested: curve endpoints and shapes, exact landing, untouched parts, loop and
  ping-pong, zero duration, and a paused clock moving nothing.

### C14b. A 2D game with all of it (2026-11-02, `balon`)

`demo/src/bin/balon.rs`: balloons rise on an orthographic 2D view; click one and it grows, fades
and bursts into particles. `cursor_on_plane` worked through the orthographic camera unchanged.

- ~~**Tweens drove `Transform` only.**~~ **Closed 2026-11-02.** A popping balloon could grow but
  not fade; the first version lowered its sprite's alpha by hand with its own timer.
  `ColorTween` (`to(colour, s)`, `fade_to(alpha, s)`) eases the colour of a `Sprite`, `Text` and
  `Material` (whichever the entity has) with the same curves and repeats as `Tween` — the pass
  arithmetic is now one function, `Repeat::position`, shared by both. Both draw paths advance it
  beside `tween_system`, and `render_parity` lists it. Tested: easing and exact landing, a fade
  moving only alpha, the system writing both a sprite and a text, a paused clock writing nothing.
- *Not a gap:* `Sprite::color` is linear, so `0.15` shows as about `0.4` in sRGB; the first
  palette looked washed out and measured exactly as that predicts.

### C15. The menu every game has (2026-11-02, `menu`)

`demo/src/bin/menu.rs` is a title menu — Start, Fullscreen, Volume, Quit — usable with the
mouse, the keyboard and a gamepad. Three of its four buttons were impossible:

- ~~**No keyboard or gamepad navigation.**~~ **Closed 2026-11-02.** `gizmo-ui` had no focus, so
  every menu was mouse-only. `UiNavigation` (a resource, **off by default** because the keys are a
  game's too): arrows / Tab / d-pad move the focus in reading order and wrap, Enter / Space / the
  south button click the focused element through `Clicked`, the mouse moving onto an element
  takes the focus, and the focused element reads as `Interaction::Hovered` so a game's hover
  colour is its focus highlight. Tested: reading order over a spawn order that is not it, both
  wraps, Tab, one-frame activation of the focused element only, off leaves the keys alone, the
  mouse taking the focus; removing the sort or the activation fails them.
- ~~**No fullscreen at run time.**~~ **Closed 2026-11-02.** `WindowMode::{Windowed, Fullscreen}`,
  a resource the windowed app applies when it changes (borderless, current monitor). Not
  unit-testable — it needs a window.
- ~~**A game could not quit.**~~ **Closed 2026-11-02.** The windowed loop ended only when the
  window closed and the headless loop never. `AppExit` (a resource) ends both after the frame that
  inserts it, through the path closing the window takes (`shut_down`: the input recording is
  written, then the event loop exits). The headless half is tested — `run` returns after the
  third frame when the game asks on its third.
- ~~**No text input.**~~ **Closed 2026-11-02.** The input layer reported physical keys only — a
  game could read `KeyA` but not tell `a` from `A`, and could not read `ş` at all — so there was
  no way to ask for a name. `Input::typed_text()` is this frame's text as the keyboard layout
  wrote it (winit's `KeyEvent::text`, control characters dropped), and `gizmo::ui::TextInput` is
  a field: a click focuses it (a click elsewhere, Escape or Enter leaves), it takes the typed
  text up to `max_chars`, Backspace deletes, Enter marks it submitted for a frame; its `Text`'s
  own content is the placeholder, and the draw path shows the value, with a caret while focused.
  While a field has the keyboard, `UiNavigation` leaves the keys to it — otherwise Space and Enter
  typed into a name would also press the focused button. Tested on the edit rules, focus through
  clicks, and the navigation hand-off. The menu asks for a name and remembers it.
- ~~**Nothing survived a restart.**~~ **Closed 2026-11-02.** Menu settings and every game's best
  score were lost on exit; the engine kept scenes and the editor's own preferences, nothing for a
  game. `gizmo::app::save::SaveData` — `open(game)`, `get::<T>` / `set` / `remove`, `save()` —
  under the platform data dir (`localStorage` in the browser). A write is atomic (temporary
  file, then rename), and a save it cannot read is **moved aside** (`save.json.bad`, `.bad.1`, …)
  rather than overwritten by the next save. Tested: a round trip of numbers, strings and a
  struct, a wrong-typed read, a corrupt file kept twice over, safe names; removing the move-aside
  fails it. The menu remembers its volume and fullscreen, `kristal_avcisi` its best score.

- ~~**Nothing could be dragged.**~~ **Closed 2026-11-02.** The volume control was a button that
  stepped by 25 % because a slider needs a drag, and `Interaction` is a per-frame state with no
  notion of one. `gizmo::ui::Drag` (opt-in on any element): it starts on a press that **begins**
  on the element — sliding onto it with the button held starts nothing — follows the pointer
  **off** the element until the release (captured), and reports the drop for one frame
  (`just_ended`), with `start`, `position` and `delta`. Under a finger it works the same, the first
  finger being the mouse. Tested on a press-drag-off-release-slide-on sequence; dropping the
  capture or starting on a slide fails it.
- ~~**No slider.**~~ **Closed 2026-11-02.** Built from a `Drag` by hand it took the menu about forty
  lines — a fill child, two `ZIndex` layers to keep it under the label — and was unreachable from
  the keyboard. `gizmo::ui::Slider` on a `ButtonBundle`: a drag across it sets `value` from the
  pointer's place on the track (captured, clamped), and while it has the `UiNavigation` focus
  ←/→ and the d-pad step it instead of moving the focus (↑/↓/Tab still do). `just_changed`,
  `just_released`. The engine paints its `fill` over the background, under the label. Writing the
  keyboard test found a real double action: the right arrow that moved the focus onto a slider
  also stepped it, in the same frame — `UiNavigation::moved_this_frame` now keeps the two apart.
  Tested on drag, capture, release and both key paths; ignoring the focus move, letting ←/→ move
  the focus, or setting the value only when a drag starts each fails them. `menu`'s volume is one.

- ~~**One language.**~~ **Closed 2026-11-02.** Every demo wrote its strings in Turkish in the
  source; a game shipping a second language had no table to put them in and no way to switch at
  run time. `gizmo::app::locale::Locale` (a resource, in the prelude): JSON tables per language
  (nested objects become dotted keys; a table with a non-string value is refused whole), `get`
  falling back to the first language loaded and then to the key itself — a missing string shows
  as its key, where it is noticed — and `missing()` listing every key no table had; `format` fills
  `{name}` placeholders; `system_language()` reads `LC_ALL`/`LC_MESSAGES`/`LANG` or the browser's
  `navigator.language`. `LocalizedText` beside a `Text` is resolved **at draw time** (after a
  `TextInput`'s value, so a field's placeholder is translated too), so `set_language` relabels
  everything on the next frame. Tested on the lookup chain, placeholders, a refused table, tag
  normalisation and the draw-time resolution; a guard fails if the draw loop stops asking. `menu`
  is bilingual with a language button, and opens in the system's language (checked by screenshot
  under `LANG=en_US` and `tr_TR`). Plurals since 2026-11-03: `format_count(key, n, args)` and
  `LocalizedText::with_count` pick `key.one` for 1 and `key.other` otherwise, the forms always from
  **one** language (the current one if it has either, else the fallback — mixing them turned a
  Turkish 1 into the English "1 coin" in the first draft); Turkish writes only `other`, since the
  noun stays singular after a number. CLDR's full rules since 2026-11-07 (`icu_plurals`), Russian, Arabic
  and Polish included. Right-to-left text is in `text/shape.rs`: bidi, then shaping.

- ~~**No typed-out text.**~~ **Closed 2026-11-03.** Dialogue and announcements had no way to
  appear a character at a time. `Typewriter` (in the prelude) beside a `Text`: the label draws the
  first `visible()` characters of what it would otherwise show — its content, a `LocalizedText`'s
  string, a field's value — and a new string types from the top; `skip()`, `just_finished()`.
  Advanced by both draw paths on the animation clock (`render_parity` lists it). Tested on typing,
  finishing once, a new line, a skip, and a guard on the draw loop's cut; not restarting on a new
  line, or holding `just_finished` past its frame, fails it. `menu`'s announcements type out.

- ~~**No progress bar, no switch.**~~ **Closed 2026-11-03.** A health bar was two nested nodes
  with a percentage width kept in step by hand, and "Fullscreen: Off" a button relabelled on every
  click. `ProgressBar { value, fill }` (the engine paints the fill, like a `Slider`'s) and
  `Toggle { on }` on a `ButtonBundle` — every `Clicked` flips it, so mouse, finger, Enter and the
  gamepad all do — with a check box drawn at its left edge. Tested on one flip per click (a press is
  not a click) and on the drawn parts; flipping every frame fails it. `menu`'s fullscreen is a
  `Toggle`; `ritim` shows the song's progress in a `ProgressBar`.

- ~~**No reverb.**~~ **Closed 2026-11-03.** The only effect in the audio path was the underwater
  low-pass; a gunshot in a hall and one in a field sounded the same. `AudioManager::set_reverb(
  Option<Reverb>)` — `Reverb::room()` / `hall()` / `cave()` or any `room` / `damping` / `wet` —
  is Freeverb (eight damped feedback combs and four all-passes per channel, the second channel's
  delays spread), built as a stage inside every source the way the muffle is, so one store turns
  it on for every sound already playing. Off is bit-exact and runs no filter; a reverberated
  sound keeps playing its tail after the input ends, until a frame stays below 1e-4 or three
  seconds pass; channels reverberate apart; a seek clears the filter memory. Tested device-free:
  off = input, a click rings and decays and the tail ends, a bigger room rings longer, a silent
  channel stays silent, switching off is heard on the next sample; cutting the tail with the input
  or sharing one channel's state fails them. `poligon` plays in a hall, **V** toggles it.

- ~~**Nothing kept the mix under 1.0.**~~ **Closed 2026-11-03.** Every sound was added into the
  device's mixer and the sum had no ceiling: rapid fire in `poligon` (noise at 0.35 plus its reverb
  tail, several at once) went past 1.0 and the device clipped it. `AudioManager::set_limiter(
  Some(Limiter::default()))` puts a brick-wall limiter on the sum — instant attack, a release
  (100 ms default), one gain per frame — bit-exact under the ceiling, off by default;
  `take_limiter_gain()` reports how far it went. The players connect to a bus the manager owns now,
  which needs a silent keep-alive input: without it the first silence unplugged the bus on a real
  device (measured). `poligon` turns it on.

- ~~**No EQ and no compressor.**~~ **Closed 2026-11-11.** The mix could be capped but not shaped or
  evened out. `AudioManager::set_equalizer(Option<Equalizer>)` — up to four bands, low shelf, bell and
  high shelf (`Equalizer::new().low_shelf(120.0, 3.0).peak(900.0, -2.0, 1.2)`), biquads from the *Audio
  EQ Cookbook* with their history per channel and in `f64` — and `set_compressor(Option<Compressor>)` —
  threshold, ratio, attack, release, makeup; `take_compressor_reduction()` for a meter — sit on the sum
  before the limiter: equalize, compress, limit. Both are bit-exact while off, the compressor below its
  threshold too, and they reach the audio thread without a lock. Tested device-free, by the gain a sine
  comes through with: a +12 dB shelf at 200 Hz moves 40 Hz by 12 ± 0.5 dB and 5 kHz by under 0.3, a bell
  its centre by 6 ± 0.2 and the far ends by under 0.5, bands add, a silent channel stays silent (shared
  history fails four of these); −6 dBFS into −18 dB at 4:1 settles at −15 ± 0.5 dBFS with one gain per
  frame, makeup lifts it, the reduction is on after six attack times and gone after the release. The
  compressor hears a peak envelope that holds a tone's peak between cycles: following the wave down to
  each zero crossing, it settled 0.87 dB short.

- ~~**A list could only be scrolled with a wheel.**~~ **Closed 2026-11-03.** A touchpad without a
  wheel, or a finger, could not reach the end of a `Scroll` list. Its thumb is drawn now (its
  length the visible share of the content, its place the offset's share of the travel) and can be
  dragged — captured until the release, clamped; a press on the track jumps there. The strip along
  the right edge belongs to the bar: a press there is not a press on the list item under it, or
  dragging the bar would click whatever it was released over. Tested on the thumb's geometry, a
  drag past the box, the clamp, the release and the strip; dropping the strip rule, the grab
  offset or the capture each fails it.

- ~~**No select list.**~~ **Closed 2026-11-03.** A quality or difficulty setting was a button
  cycling its label. `gizmo::ui::Dropdown { options, selected }` on a `ButtonBundle`: a click opens
  a list below it, drawn by the engine above every UI layer in the button's own text style; a press
  on an option picks it and closes the list, a press elsewhere closes it unchanged; **while open
  the list takes the pointer** — nothing under it is hovered, pressed or clicked, and
  `pointer_over_ui` counts it; with the navigation focus ←/→ and the d-pad step through the
  options (they do not move the focus off it). `just_changed`, `set_open`. Tested on open, hover,
  pick, the button underneath, close-without-change and the keyboard; letting the pointer through
  the open list, or letting ←/→ move the focus, fails it. `menu` has a difficulty list whose options
  follow the language.

- ~~**A list could not be flicked.**~~ **Closed 2026-11-03.** On a phone a list moves under the
  finger and keeps sliding when let go. A finger that comes down on a `Scroll`'s content and
  travels past an 8 px slop now scrolls it with the finger — and from then on the press is a
  scroll, not a tap: the item under it is neither pressed nor clicked when the finger lifts, or
  every scroll would end by selecting whatever it was let go over. Released, it slides on at the
  finger's last speed, decaying (×0.05 a second), and stops at the edges. A tap in place still
  clicks the item; a mouse dragging across a list does not scroll it. Tested on all four, a fling
  that must stop short of the edge; dropping the click cancellation, the slop or the finger-only
  rule, or the decay, each fails it.

- ~~**Holding a key did nothing more than tapping it.**~~ **Closed 2026-11-03.** `just_pressed`
  fires on the press only (the OS's own repeats are not new presses), so a held ↓ moved a menu's
  focus one button and a held → stepped a slider once — and a grid game's held arrow walked one
  tile. `gizmo::core::input::HoldRepeat` (in the prelude): fires on the press, then after `delay`,
  then every `interval`, catching up on a long frame. `UiNavigation` reads ↑↓←→ and the d-pad
  through it (0.4 s, then ten a second), and sliders and dropdowns now take their steps from the
  navigation (`sideways()`), so all of them repeat. Writing it found that a repeat on its own
  swallows the second of two taps in consecutive frames (it looks like one hold); a new press now
  restarts it. Tested on the timing in exact steps, release, a held ↓ walking the list, and the
  quick double tap; dropping the restart fails it.

- ~~**The keyboard walked the focus out of sight.**~~ **Closed 2026-11-03.** In a long menu
  inside a `Scroll`, a held ↓ moved the focus past the bottom of the box and kept going, unseen.
  When the keys (or the d-pad) move the focus, the nearest `Scroll` around the focused element
  now scrolls just enough to show it — its bottom meeting the box's when it is below, its top when
  it is above. A focus moved by the mouse does not scroll anything. Tested both ways and with the
  mouse; reversing the upward shift fails it.

### C16. Every game wrote the same three lines (2026-11-02)

~~**No timer.**~~ **Closed 2026-11-02.** `balon`, `kale` and `yikim_ustasi` each counted down by
hand — `spawn_timer -= dt; if spawn_timer <= 0.0 { spawn_timer = 0.9; … }`, a `cooldown: f32` on a
tower — and that shape throws away the time past zero, so a 1 s spawner at 7.5 fps fires every
8 frames (1.07 s) and a long frame fires once instead of twice. `gizmo::core::Timer` (in the
prelude): `once` / `repeating`, `tick(dt)` returns how many periods the step crossed and keeps the
remainder, `just_finished` / `finished` / `fraction` / `remaining`, `reset`, `set_duration`,
`pause`. A plain value — a resource field, a component, a local — ticked by the game, so it runs
on game time. Tested: catch-up and remainder, sixty fires a minute at 30/60/144/7.5/45.5 fps,
once-stays-finished, paused/negative/NaN/zero/infinite inputs; dropping the remainder, firing
once per tick or ignoring pause each fails them. `balon`'s spawner and `kale`'s spawner and tower
reload use it.

### C16b. The seventh game: many things born and killed (2026-11-02, `nisanci`)

`demo/src/bin/nisanci.rs` is a twin-stick arena shooter — WASD or the left stick to move, the
mouse or the right stick to aim, eleven bullets a second, sparks, waves of enemies. Nearly all of
it was already there (`move_axis`, `right_stick`, `cursor_on_plane`, `Timer`, `one_shot` +
`DespawnAfter`, `CameraShake`, `ScreenFade`); one thing was not:

- ~~**A mistyped mesh key failed again for every entity.**~~ **Closed 2026-11-02.**
  `MeshSource("standard_sphere")` (the key is `"sphere"`) is taken for a file path; the read fails,
  and the failure was not cached — so every bullet retried the disk, logged another
  `OBJ load failed` and uploaded another empty buffer, eleven times a second. The empty mesh is now
  cached under the key (collection drops it once nobody holds it, so a file that appears later
  still loads), and for a name without an extension the error lists the primitive keys. GPU-tested:
  two requests share one buffer, collection forgets it; not inserting into the cache fails it.

### C16ba. Smoke that rises (2026-12-08, Sovereignty's phase 7: chimney smoke and engine steam)

- ~~**Every particle fell alike.**~~ **Closed 2026-12-08.** The GPU particles' gravity was one
  number for the whole system (`GpuParticleSystem::gravity`, 9.81), so smoke could only be thrown up
  and fall back: Sovereignty's burning buildings, thrown up at 2.2 m/s, had their smoke back in the
  roof within a quarter of a second. `GpuParticle::gravity_scale` (in what was padding) and
  `ParticleEmitter::gravity_scale` (default 1, saved; a scene from before reads 1) give each
  particle its share: 1 falls as before, 0 floats, below 0 rises, at `-scale × gravity / drag` once
  the drag has caught up. GPU-tested: three particles at 1, 0 and −0.2 fall, stay and rise; without
  the shader's change the weightless one fell with the others.
- ~~**The particles' box (`GpuParticleSystem::region`, what the level of detail measures from) was
  their first speed in a straight line.**~~ **Closed the same day.** A falling spark's box stopped
  short of its fall, and rising smoke would have been outside its own. It is now where the motion
  the compute pass steps can take each particle (`reach`: the gravity's share and the drag,
  turning points included); tested against the stepped path.
- ~~**A particle was darkened by what the screen-space fog of war says of the ground behind it,
  not of where it is**: smoke rising from a seen chimney against unexplored ground was drawn black.~~
  **Closed 2026-12-29.** A particle takes the share of the pixel it covers out of the composite's
  darkening and is darkened by the sight at its own centre, as the tone curve will show it
  (`fog_of_war_light` in `display.wgsl`). GPU-tested both ways round and in half sight.

### C16aq. What a click lands on, before and after the click (2026-11-30, Sovereignty)

Sovereignty's playtest: villagers sent to a tree or a foundation gave no hint of what they would do
— a strategy game's cursor says it before the click (an axe over a tree, swords over an enemy), and
a mark says where the order went after it, and an order onto an obstacle should end beside it.
Five gaps, closed:

- ~~**Only a click found out what was under the pointer.**~~ **Closed.** `rts_frame` picked the
  `Selectable` under the pointer for a click or a right click, from candidates it built and kept to
  itself; a game wanting to show it beforehand had to project and pick again by its own rule, which
  could disagree with the click's. `gizmo::rts::under_pointer(world)` is the same pick, any time:
  `None` over the ground or the interface.
- ~~**An order left no mark.**~~ **Closed.** Units walked where the player right-clicked, and nothing
  showed where that was (the same playtest: "they go where I click, but it doesn't show where I
  clicked"). `rts_frame` keeps the last order's target and `rts_overlays` draws a ring there for
  `ORDER_MARK_S` (0.6 s), shrinking — on the ground clicked, or at the feet of the thing clicked —
  in `RtsStyle::order_mark`.
- ~~**An agent sent into an obstacle had no route.**~~ **Closed.** `find_path` gives no route to a
  blocked cell (rightly: it is a query), and the navigation system passed the target straight to
  it — so a right click on a building, a tree or the ground they cover left the agent steering
  straight at it, into the wall, and warned "some agents could not be routed" (three times in the
  playtest's logs). The system routes a blocked target to the open cell beside it — on the nearest
  ring that has one, the cell of those nearest the agent, within `TARGET_SNAP_CELLS` (8) — and
  the agent arrives there.
- ~~**The selection ring was a filled disc.**~~ **Closed.** It was a flattened cylinder: under a
  selected building it covered the whole footprint. It is a torus whose band stays about 12 cm
  thick (`RING_BAND`) whatever the ring's size.
- ~~**Separation pushed off enemies as well as friends.**~~ **Closed.** A game spacing its units by
  their size (riders 2.3 m apart, a person 1.1 m) pushed its spearmen off the riders they were
  fighting: separation took every neighbour. `NavAgent::with_separation_group(g)` separates an agent
  from its own group alone; without one, from everyone as before. Avoidance is not limited by it.
  (Sovereignty keeps one spacing for every unit for now: with riders spread out instead of stacked,
  its spearmen lost a fight they used to win — a balance question, not the engine's.)

### C16bk. Sound with no device, pulled by its owner (2026-12-09, Sovereignty's showcase; `ritim`)

A game filmed with no window (Sovereignty's showcase: `GpuFrames`, each frame read back and handed
to `ffmpeg`) was silent: its sound went to the output device, if there was one, at the device's
pace — not the film's, which draws a frame in whatever time the GPU takes. And a headless `--test`
could not hear: `ritim --test` judged its notes by the frame clock, so the clock its test checked
was not the one its window plays by (the music's position).

- ~~**No mix without a device.**~~ **Closed 2026-12-09.** `AudioManager::offline(channels, rate)`
  is the manager with nothing playing it, and an `OfflineMix` its owner pulls: `pull(frames)` is
  the next so many frames of the whole mix (buses, reverb, the master's equalizer, compressor and
  limiter), channels interleaved — a frame's length after each frame, and the sound keeps step
  with the pictures however long they take. A sound's `position` follows what was pulled.
  Tested device-free (silence before a sound, both channels after it); `ritim --test` now plays
  its music into one and judges every note by the music's position, as its window does, and
  fails if the music is not heard.

### C16bj. A run kept as its commands, and played again (2026-12-08, Sovereignty's roadmap [MOTOR #9]; `tekrar`)

~~**Nothing recorded a simulation's commands.**~~ **Closed.** A strategy game whose simulation changes
only through commands at fixed steps replays bit for bit from its start and its commands; what it
kept was its own list, and nothing said when a replay had stopped playing the same (a game changed
since, a command lost) — it would quietly show another match. `PlaybackData` records a window's
input frame by frame, which is not a simulation's orders.

- **`gizmo_core::replay`** — in `gizmo-core`, beside `input`'s records: no renderer, no window, a
  server keeps one. `Replay<H, C>`: the game's header `H` (what to set up — map, seed, players,
  version), every command `C` with the step it was applied at (`Stamped`), the state hash every so
  many steps (`Checkpoint`) and the last step. The engine hashes nothing: the hash is the game's,
  over what its simulation owns.
- **`Recorder`**: `record(step, command)` as each is applied, `stepped(step, hash)` after each step —
  a checkpoint every `every` steps, the hash asked for only then. A step that goes back is refused
  (`ReplayError::OutOfOrder`).
- **`Playback`**: `due(step)` gives the commands to apply at a step in their recorded order (and any
  stamped earlier not yet given), `check(step, hash)` compares a checkpoint and returns a
  `Divergence` (the step, the hash recorded and the one found) when the run plays differently,
  `finished`, `progress`, `checked`.
- **Kept as text**: `to_ron` / `from_ron`, `save` / `load` — a command to a line. The container's
  own `FORMAT` is read first and a replay of another refused before its body is read
  (`ReplayError::Version`); one of other types is `ReplayError::Format`.
- **Speed is the game's clock**, not the replay's: the frame's time times the speed, in integer
  nanoseconds, is the steps to run; `tekrar` watches at ×1, ×2 and ×4 that way.

Tests: `gizmo_core::replay` (a run played again ends the same and matches every checkpoint; kept as
text and read back; a command changed caught at the first checkpoint after it; a lost one caught;
commands come out at their step and a step passed over gives its own late; steps that go back
refused and a hash asked for only at a checkpoint; another container format or other types
refused). `tekrar --test`: a minute of twelve tokens under an autopilot's orders recorded (1 200
steps, 178 orders, 60 checkpoints, 14 kB of text), read back from text equal, watched at 60 frames a
second at ×1, ×2, ×4 in 3 600, 1 800 and 900 frames with all 60 checkpoints matched and the recorded
end; one order moved by a centimetre stops the playback at the first checkpoint after it, one order
dropped likewise.

Not done: replays across platforms (the design's server-less lockstep and cross-platform replay are
a later item — floating point differs between machines); seeking backwards (a replay plays forward
from its start; snapshots to jump back to are the game's saved games, not this); compression (a
minute is 14 kB of text — an hour's match some hundreds of kB).

### C16bi. A minimap (2026-12-06, Sovereignty's roadmap [MOTOR #7]; `harita`)

~~**There was no minimap.**~~ **Closed.** A screen sprite could show pixels a game wrote at runtime
(`SpriteImageWrites`), a sprite on a UI node filled its box, and the sight grid gave a byte a cell; but
nothing mapped the ground to a canvas, painted the layers a strategy game's minimap has, outlined
what the camera sees or turned a click on the minimap into a world point — and a click on it would
also have been a click on the world behind it, had the minimap not been a UI node.

- **`gizmo_rts::minimap`** (pure, no window): `MinimapArea` — a rectangle of the ground (`new` /
  `centred`) on `width × height` pixels, both ways (`fraction_to_world`, `pixel_to_world`,
  `world_to_pixel`, `pixel_of`); +X right, +Z down, so north (−Z) is up and the rows run as a
  `SightGrid`'s do. `MinimapCanvas` — RGBA8, top row first, painted in layers over a kept base:
  `set_base` (a colour per world point, once) or `set_base_rgba`; `clear`; `tint_cells` (a value a
  cell of a `CellLayout` and a palette, alpha as coverage — who holds each region) and `tint` (a
  colour per world point); `shade_sight` (the fog from the same bytes `write_texels` gives the fog of
  war: never seen, seen before, in sight — the grid's cells need not be the canvas's pixels) and
  `shade` (any grid of bytes); `icon` (a filled square of a colour and size at a world point); `line`,
  `outline`, and `write_with_outline` (a copy with the view outlined, the canvas left as painted).
- **Cheap:** each layer walks the canvas in runs of pixels over one cell, in `u16` (the loop widens),
  allocating nothing. 256 × 256 (release, a loaded desktop): clear 5 µs, tints 40 µs, the fog from
  80 × 80 cells 45 µs, 600 icons 15 µs; `harita`'s whole repaint ~0.14 ms, five times a second.
- **`gizmo::rts`'s widget** (`render` + `physics` + `ui`): `minimap_image(renderer, &area)` loads the
  image where the game has the renderer (its scene setup); `minimap_spawn(world, image, area, at,
  size)` puts it on a UI node (`ZIndex(10)`, absolute at `at`, the game may give it a border) and
  inserts the `Minimap` resource; `minimap_place` moves it (no change, no write);
  `minimap_paint(world, |canvas, world| …)` clears to the base and hands the canvas over;
  `minimap_show` sends the picture through `SpriteImageWrites` with the camera's view outlined when it
  was painted or the outline moved by a pixel (a still camera sends nothing; a write still waiting is
  replaced, not queued) — so the outline follows the camera every frame while the layers are painted
  a few times a second; `minimap_input` gives `MinimapPointer { look, order }`: a left press inside
  and the drag after it (kept to the map's edge when the pointer leaves) a point to look at, a right
  press a point to order to — on the `HeightField` when there is one. The engine moves no camera.
- **`camera_footprint(world, reach)`**: the window's four corners cast on the ground (the
  `HeightField`, else the plane at `RtsBindings::ground_height`); a corner above the horizon or
  further than `reach` along the ground is pulled in to `reach` the way it looks, so a camera tilted
  to the sky still gives a trapezium.
- **A press on the minimap is not the world's:** no new mechanism was needed — `rts_frame` already
  asks `pointer_over_ui`, and the minimap is a node. So no box starts on it, a drag from it ends no
  box, and a right click on it gives no ground order (`a_click_on_the_minimap_is_a_world_point_and_not_the_worlds_click`).
- **Touch:** the first finger drives the mouse's left button (`Input::on_touch`), so a tap or a drag
  on the minimap looks there (`a_tap_works_as_a_click`). A finger has no right button: ordering by the
  minimap on a phone needs the game's own gesture (an armed move command, a long press).

Tests: `gizmo_rts::minimap` (the mapping both ways, north up; the base kept and cleared to; tints by
alpha, from cells and per point, of the wrong length nothing; the fog from a coarser, offset, smaller
grid and from a `SightGrid`, the fog of war's bytes; icons centred, even sizes, cut at the edge; the
outline joined, cut to the canvas, a kilometre-wide view cheap, NaN nothing); `gizmo::rts`'s widget
(a click and a drag are world points and not the world's, a right click is an order and the rules
give none, off the minimap the world has its clicks; a tap; the outline follows the camera and is
sent only when it moves; corners above the horizon pulled in).
`harita --test`: 251 repaints over fifty seconds — the hall's icon, a never-seen corner black, your
region in sight tinted, the scout's trail dimmed (208 checks), each enemy drawn exactly when in sight
(0 wrong); a click on the minimap looks at the point under it exactly, the drag after it at the map's
corner, the selection untouched; the view outline at the camera's new footprint and gone from the
old; a right click on the minimap sends the two selected soldiers 36 m nearer in 3 s, the rest stay;
a click in the world still selects.

Not done / seen in the render: the minimap is a 256 × 256 canvas drawn at 240 px and sampled
linearly, so the one-pixel outline and 3-pixel icons are a little soft (a canvas the size it is
shown, or nearest sampling, is the game's choice); the fog's edge is the sight cells' staircase
(3 pixels a 2 m cell); ~~a minimap that turns with the camera is not offered (Sovereignty's north is
always up)~~.

**One that follows and turns, 2026-12-30:** `Minimap::view` takes a `MinimapView` — a centre, the metres
across, which world direction is up, and `round()` for a disc — and `camera_heading(world)` is the
direction to give it, right at every pitch (from the camera's right, which stays level when it looks
straight down). The canvas is painted north up as ever; `MinimapCanvas::write_view` reads it turned,
filtered, clear past the map's edge, with the view outline drawn a pixel wide on the result, and a click
or a drag goes through the same view, kept to the map. A new view is resampled and sent, 256 × 256 in
0.6 ms (release, a loaded desktop), so a camera that turns pays it every frame and one that stands still
nothing. Icons turn with the ground. Not measured on a phone.

### C16bh. What each player sees (2026-12-06, Sovereignty's roadmap [MOTOR #6]; `sis`)

~~**The fog of war was drawn, but nothing said what a player sees.**~~ **Closed.** The renderer has
drawn a `FogOfWar` since 2026-11-27, and a game filled its bytes itself; the grid of unexplored,
explored and visible cells under it — game state, which an authoritative server runs with no
renderer — was missing.

- **`gizmo_rts::sight`** — in `gizmo-rts`, not the renderer (a server does not build it) and not
  `gizmo-terrain` (sight is a strategy game's rule, not the ground's). `SightGrid` (per player,
  `width × depth` cells over a rectangle, `new` / `centred` as `PlacementGrid`); `update(player,
  sources)` with `SightSource { at, radius }` per eye — the radius is the game's (high ground's bonus
  included). A cell is visible when its centre is within a radius (the cell an eye stands in always
  is), explored once it has been, never unexplored again. Queries: `state`, `visible`, `cell_state`,
  `state_over` (the most a player knows of a footprint: a building is seen when any of it is),
  `visible_cells`, `revision`, `states` (row order, for a state hash), `write_texels`.
- **Deterministic:** an eye's centre and radius are rounded once to 1/256 of a cell (in `f64`); every
  cell is then decided in integer arithmetic (a row's span is one integer square root), and nothing
  iterates a hash map. The same eyes in any order give the same cells.
- **Cheap:** a cell's state is the stamp of the update that last saw it, so nothing is cleared and an
  update costs the cells painted, not the map; whether anything changed is counted on the way.
  Measured (`sis --test`, release): 400 eyes of 8–18 m, **~115 µs** an update on Sovereignty's 160 m
  map spread out, ~105 µs as one army, ~145 µs on a 512 m map; writing the texels 4 µs (160 m) and
  43 µs (512 m). At five updates a second that is ~0.6 ms a second for each player.
- **`gizmo::rts::sight_to_fog_of_war`** (facade, `render`): one player's grid into the `FogOfWar`
  resource — its rectangle, a byte a cell for the three states the game chooses, `version` bumped
  only when a byte or the shape changed. In the facade because it is where `gizmo-rts` and the
  renderer meet; `write_texels` itself is bytes in the renderer's row order, which a minimap reads too.
- **Unseen units:** `IsHidden` already hid an entity whole (not drawn, no shadow, inherited, crowds
  included), so the game marks another player's unit with it when `visible` says no. What it did not
  do: **a hidden unit could still be clicked, boxed, ringed and given a health bar** — with
  `BarMode::Always` a damaged enemy in the fog showed its bar. `rts_frame` and `rts_overlays` now
  leave out what `IsHidden` hides, on the entity or an ancestor
  (`a_hidden_unit_is_not_picked_and_shows_no_overlay`).
- **Ghosts of buildings: left to the game, on purpose.** What a player last saw of a building is that
  player's memory — game state, saved and hashed with the match. The engine offers `state_over` to
  ask about a footprint; `sis` shows the pattern in a dozen lines: remember the building while its
  footprint is visible, show a copy as remembered while it is only explored, forget it when the place
  is seen again without it.

Tests: `gizmo_rts::sight` (a disc counted by centres; left behind is explored and stays; an update
says whether anything changed and the revision follows; an eye's own cell, eyes off the grid, at the
end of `f32` and not finite; texels in the fog's order; footprints; 200 eyes in any order give the
same cells, checked against the definition cell by cell; renumbering after four billion updates);
`gizmo::rts::fog` (the fog takes the grid's shape, its version moves only on a change).
`sis --test`: 375 sight updates as a scout walks a loop and a half, every cell against the definition
(0 wrong; 342 within 2 cm of an edge, decided by fixed point), 0 explored cells gone back, texels and
version 0 off, five patrolling soldiers hidden exactly when out of sight (0 wrong over 22 500
soldier-frames), the tower's ghost standing at the height last seen while the real one rose (0 wrong).

~~Not done: the edge of sight is the cells' (2 m) staircase, softened only by the texture's bilinear
filter~~ — **closed 2026-12-30**: `FogOfWar::smooth` draws it through a cubic B-spline, a soft line about a cell
wider, on both draw paths and for particles; off by default. ~~Line of sight blocked by walls or
hills is not modelled~~ — **closed 2026-12-30**: `SightGrid::update_over` with a `SightRelief`, a height a cell
(from a function, walls and buildings raised on it). A cell is seen when nothing between rises above the line from
the eye (`SightSource::eye`, 1.7 m) to as high over the cell; in integers, mutual, and no slantwise wall leaks at its
corners. 400 eyes of 8–18 m: ~1.0 ms an update on 160 × 160 cells, ~0.4 ms on 80 × 80 (0.11 ms without a relief).

### C16bg. Ground a game owns: heights, levelled sites, painted layers (2026-12-06, Sovereignty's roadmap [MOTOR #8]; `zemin`)

~~**The ground was a file's recipe or a game's own shader.**~~ **Closed.** `Terrain` was a heightmap
path, and `terrain_triangles` / `terrain_collider` turned samples into a mesh and a collider, but
nothing held the ground as something a game edits: no level site for a building, no paint, and the
one painted ground in the tree was `dunya`'s own WGSL. A strategy game keeps its simulation on the
ground (sight from higher ground, a bonus downhill) on a server with no renderer, so the ground has
to live below the renderer and the renderer has to draw that, not a copy of it.

- **`gizmo-terrain`, a Stage A crate** over `gizmo-math` and `gizmo-physics-core` (without its ECS,
  for the collider) — not `gizmo-rts`, because the ground is not a strategy game's alone (`dunya` is an
  open world), and not the renderer, which a server does not build. `TerrainGrid` (samples centred on
  the field's origin, as the mesh and `Collider::heightfield` are; `cell_corners` is the one place
  the cell's diagonal is written, `interpolate` the same two planes); `HeightField` (`height_at`,
  `normal_at`, `triangles`, `collider`), all three the same surface — `terrain_triangles` and
  `terrain_height_at` now go through it.
- **`HeightField::flatten(&Flatten)`**: an axis-aligned footprint (a grid game places square to its
  grid, and an axis-aligned rectangle covers whole cells, so every point of it is level; a rotated one
  would level a jagged superset and nothing needs it) to `Level::Mean` or `Level::Height`, a smoothstep
  band `falloff` metres wide back to the ground, nothing written beyond it. It returns `Flattened`:
  the level, the footprint's samples and the `SampleRegion` changed. Footprint samples are **pinned**:
  a later band leaves them, so a row of buildings stands level each; a later footprint over them moves
  them and says how many (`moved_pinned`). `unpin` for a building pulled down.
- **`GroundPaint`**: 1 to `MAX_GROUND_LAYERS` (5) weights per sample, summing to one; `Brush::circle`,
  `Brush::path` (painted once along its length, so a joint is no darker), `hardness`, `strength`;
  `paint_with` for rules; `weight_at` reads between samples as the triangles blend.
- **`gizmo_renderer::ground`**: `dunya`'s terrain shader lifted and made general. `GroundSurface` — its
  layers (`GroundLayer`: roughness, `triplanar`, `Variation` from another layer read very large),
  `tile`, the second scale against tiling, and a `HeightCover` (one layer laid over others between two
  heights: a shore's sand, a peak's snow) — generates a solid surface that only reads the layers that
  show; `Renderer::add_ground_surface` registers it in one call. Layer 0 is what the paint leaves;
  layers 1–4 ride in the vertex colour's RGBA (`ground_vertices`, `paint_colour`), which needed
  **`SurfaceInput::vertex_alpha`**: a surface was handed the colour's RGB only. `ground_material` is
  the `MaterialDesc`: textures one per layer, in layer order, one size, sRGB. `dunya` runs on it now,
  its `arazi.wgsl` gone.
- **The pointer on hills** (added the same day, for Sovereignty's hills): `gizmo::rts` found the
  ground under the cursor on a plane (`RtsBindings::ground_height`), so on a hill seen at a slant a
  right click landed metres behind it. `pointer::ray_on_heights` / `cursor_on_heights` march the ray
  down onto a `HeightField` and halve to the surface; `rts::ground_under_cursor` uses the world's
  `HeightField` resource (centred on the origin) when there is one, else the plane, for orders and the
  placement ghost alike. Test: `rts::frame::with_a_height_field_a_right_click_lands_on_the_hill`;
  `zemin --test` casts a slanted ray at every 53rd drawn triangle (967/967 land on it, on the surface
  to 0.0000 mm).

Tests: `gizmo-terrain` (height_at on every drawn triangle and on the samples, a ray on the collider
at the same height; a footprint level at every point, by the surface and the collider; outside the
band the same to the bit, everything changed inside the region; the band monotonic outward on a slope
in eight directions; a neighbour's band leaves a footprint level; weights sum to one after every kind
of painting; a brush changes nothing beyond its radius; a path paints its joint once).
`gizmo_renderer::ground` (the surface composes into the G-buffer, lit, glass, shadow and forward-only
shaders with one layer and with five of every kind; the mesh is the field's triangles with the
paint's weights). `systems::render::ground_render_tests::each_painted_layer_is_drawn` (GPU): a ground
painted all one layer is that layer's colour in the G-buffer, all five — layer 4 failed with the alpha
not handed to the surface. `zemin --test`: seven buildings on hills (three in a row): every footprint
level to 0.000 mm, the physics' ray on the field's collider within 0.013 mm of the drawn triangles
over 1384 rays, 23 676 samples beyond every band bit-identical, the paint's sums 1 ± 1.2e-7.

**What a rebuild costs** (160 m × 160 m, release): at 2 m, vertices 0.9 ms, collider 3 µs, a
footprint 2 µs, the welded upload 5.4 ms (2.1 ms unwelded); at 1 m, 3.5–4 ms, 20 µs, 5 µs, and 32 ms
welded (11 ms unwelded). At 2 m a game rebuilds the whole field after an edit; at 1 m the upload is a
hitch, and the cause is that `ground_vertices` is a triangle list, six vertices a sample, which the
upload welds back to one. `MeshData::with_indices` (since 2026-12-10) takes one vertex a sample and an
index list as they are; ~~a ground made that way is the half still open~~.

**Closed 2026-12-29.** `ground_mesh` makes a vertex a sample and an index list, and `ground_mesh_changing` the
same for a ground edited in play, uploaded without the analysis a mesh that stays is given (its coarser level,
whether it closes), which was most of the hitch. Made and uploaded at 1 m, on an RTX 3050 laptop: about 29 ms
before, 2.3 ms changing, 15 ms staying; at 2 m, 0.6 ms changing. `triangles_close`, which every mesh that stays
is asked, took 5.5 ms of it and takes 2.6 (no sort of all edges, a cheaper hash).

Left for the game: rotated footprints, a ground drawn in pieces (the region says which), roads cut
into the ground (they are paint, or `MeshData::ribbon` laid on `height_at`), and saving the field and paint
(neither is a component yet; a game keeps them in its own state).

### C16bf. Rails (2026-12-06, Sovereignty's roadmap #15; `ray`)

~~**Nothing ran on track.**~~ **Closed.** The road network (`Graph`) knew what was joined and the
shortest way, but there was nothing that runs on track alone and never into another. `gizmo::rts::rail`:

- `RailNetwork` — track laid on a grid cell by cell (`lay`, `lay_all`, `lift`), each piece joined to
  the pieces beside it. Where track meets three or four ways, or ends, is a node (a switch, a
  crossing, a platform: `is_node`, `is_end`); between two nodes a stretch (a loop with no node gets
  one). `route` is the shortest way along the track, ties broken in a fixed order; `version` counts
  changes.
- `RailTraffic` — wagons as points on their route (`add`, `send`, `position`, `heading`, `going`:
  `Idle`, `Waiting`, `Moving`), run by `step(net, dt)` in id order. Block signalling over the
  stretches: before it runs on, a wagon books every stretch left on its route in the way it will
  run, all or none; one that would run against a stretch booked the other way waits where it stands,
  so on a single line one waits at its end for the other to come through. Wagons the same way keep
  `gap` metres behind one another. A switch or a crossing is held by the wagons a gap either side
  of it going through it the same way; one going through it another way waits a gap short of it.
  `set_passes` (a passing place at every switch: Sovereignty's Makas technology) lets two wagons
  that both may pass book against each other, meet on a line and share a switch the very way back.
  A wagon standing where another stops — a platform partway along a line, beside a station —
  takes it in beside it rather than holding it a gap short (found by Sovereignty's rail line: the
  two waited on each other for ever). Sent elsewhere halfway along a stretch, a wagon runs on to
  the next node and turns there; the
  track lifted ahead of it, it stops at the last piece before the gap. Pure arithmetic over ordered
  keys: deterministic.

Tests: `rail` (nodes and stretches of a branch, a loop and an L; a route kept to the track and cut
with it; a wagon at its speed; followers keep the gap; on a single line one waits unless both may
pass; a crossing taken one after the other; a cut ahead; a turn at the next switch; passing wagons
through a switch both ways; the same sends make the same runs). `ray --test` runs sixteen wagons
between four stations for 180 s: none off the track, two moving wagons never nearer than the gap,
each at least two trips (no deadlock), more trips with passing, and two runs identical.

Left for the game: wagons longer than a point (a train of several), speed up and slowing down,
signals a player sets, and the cost of laying track.

### C16be. Fleets afloat, and a ship that sinks (2026-12-05, Sovereignty's roadmap #17; `donanma`)

~~**Floating meant a rigid body in a fluid zone.**~~ **Closed.** To keep a hull on the water it had
to be a dynamic body in a `FluidZone`: a strategy game that moves fifty ships itself — a navigation
agent, its own fixed step — had them slide flat over the sea, or made each a body the step pushed
away from where the game put it. `Afloat` (in `gizmo-physics-dynamics::afloat`, re-exported from
`gizmo::physics`) is a kinematic hull: `afloat_system(world, time)`, once a frame after the game has
moved its ships, reads a `Swell` (two trains of waves, a sum of sines) under the bow, the stern and
both sides and sets the hull's height, pitch and roll, keeping the heading the game gave it — pitch
and roll each held within `max_tilt`. It keeps no state: the same position and time give the same
pose, and a pose read again is the same pose.

- ~~**No way to sink one.**~~ **Closed.** A floating body went down only if the game rewrote its
  mass, and a body made heavy at once went straight down, level. `begin_sinking(world, entity,
  half_extents, SinkSpec)` hands the hull to the water: `Afloat` comes off, a box collider, a dynamic
  body (its own weight `SinkSpec::hull` of the water it displaces: it floats at first) and a velocity
  (a `kick` to start a list) go on, and `Sinking` lets in `flood` times its displacement over
  `flood_time` at `flood_point` — toward the bow and low by default, so it goes down by the head.
  `sinking_system` applies that water's weight as an impulse each physics step; `FixedPhysics` and
  `GameplayPhysicsPlugin` run it with the boat controller. The water's density is read under the
  keel; a hull in no fluid zone is left as it was. `Afloat` and `Sinking` are saved with a scene.

Tests (`afloat::tests`, 5): a hull keeps its heading and place, rises and falls about its draft,
tilts no more than it may, and reads its own pose back unchanged; a still sea holds it level; the
system rides every hull; a hull out of the water does not begin to sink; flooding pulls down at the
bow. `donanma --test`: fifty ships sailing circles on a swell for 20 s — heading kept exactly,
heights −0.26 to 0.46 m, at most 10.5° of tilt; ten sunk: all ten under water, all ten down by the
head (more than 10° bow down), at most 1.1 m from where they went down; two runs bit for bit the
same. Timed (printed, not checked): the swell for 50 hulls 5.5 µs a frame; with 50 hulls sinking at
once, physics 0.44 ms a frame (release, this machine).

Left for the game: a wake and foam, and how the drawn water itself moves (the swell is the hulls',
not a surface's).

### C16bd. Water (2026-12-03, Sovereignty's phase 4, roadmap #16; `liman`)

~~**The navigation grid knew only walls and open ground.**~~ **Closed.** Water was either an
obstacle closed to everyone or ground open to everyone: a ship could sail onto land and a soldier
walk into the sea. A cell's ground is now a `Surface` — `Land` (the default), `Ford`, `Shallow`,
`Deep` (`NavGrid::set_surface_world`, `surface_at`) — and an agent's a `Travel`: `Land` walks land
and fords, a `ShallowDraught` boat sails fords, shallows and the sea (a river's ford is on its way
up the river), a `DeepDraught` ship the sea alone (`NavAgent::with_travel`). A `Mover` is the travel
and the gate key together; every query that took a key has an `_as(Mover)` form (`walkable_as`,
`find_path_as`, `find_smooth_path_as`, `smooth_path_as`, `nearest_walkable_as`,
`FlowField::build_as`, `FlowFields::get_as`) and the `_for(key)` ones are a land mover's. The
navigation system routes, snaps targets and keeps flow fields by mover: a ship sent ashore stops at
the edge of the water deep enough for it, one sent up a river it cannot sail has no route and waits
where it is.

- ~~**No shore.**~~ **Closed.** `is_shore` (open ground a land agent stands on, with shallows or
  deep water beside it), `nearest_shore`, and `landing_near(point, travel, rings)`: the shore cell
  nearest a point that a boat of that draught can come alongside, and the water cell it goes to —
  where a transport puts its passengers ashore. A galleon finds none behind a coast's shallows.
- ~~**A ship by the shore pushed the soldiers on the beach.**~~ **Closed.** Separation and
  avoidance took every neighbour: a boat with a 3 m hull moored at the water's edge turned a soldier
  walking along the beach 1.4 m aside. Agents afloat meet only agents afloat, and the rest only the
  rest (`Travel::is_afloat`). Ships avoid ships with the avoidance every agent has, by their hulls'
  radii: two galleons of 3 m on a head-on course pass 6 m apart.
- ~~**A crowd carried agents over the water's edge.**~~ **Closed.** A route keeps to its ground, but
  the pushes of a crowd and a corner taken wide did not: boats packed into a river mouth rode up its
  banks (630 steps in `liman`'s minute) and soldiers crowding a ford waded 0.63 m into the river
  beside it. The navigation system now drops the part of an agent's velocity that would carry it,
  in that step, onto ground its travel cannot cross — it slides along the shore, and stops at a
  corner. The edge is the ground's, not the obstacles': a wall put down on an agent is still walked
  out of, and on a grid with no water nothing is looked up. That is also why `alay` guards its own
  steps against the river it draws as obstacles; a river drawn as water needs no guard.

Tests (`crates/gizmo-ai/tests/water.rs`, 9): each travel keeps to its ground, a galleon's route is
deep water every quarter metre and goes round an island; a river is waded at its ford and sailed
through it, and has no way for a galleon; the shore, the nearest shore and a landing, and none for a
galleon; a flow field over the water; in the navigation system a ship sails round an island without
touching land, two ships on a collision course pass, a ship sent ashore stops at the water's edge, a
moored boat neither pushes the soldier beside it nor turns the one walking past (fails, 1.4 m,
without the rule), and a crowd at a ford and boats crowding a river take no step onto ground they
cannot cross (561 steps without the guard). `liman --test`: 0 steps on wrong ground; the galleons
6.0 m apart at their closest; 8/8 boats up the river through the ford, 4/4 galleons, 20/20 soldiers
across it; the galleon sent up the river waits at sea with no route; a landing for a boat, none for a
galleon.

- ~~**Placing a building knew nothing of water.**~~ **Closed** (Sovereignty's harbour, the same
  day). `PlacementGrid` knew only free and taken cells: water had to be taken, so no harbour could
  stand on the shore, or free, so a house went up in the sea. A cell is now also dry or water
  (`set_water`, `is_water`), and a building asks for a `Footing`: `Land` (every cell dry — the
  default, and what `is_free` means) or `Shore` (at least half its cells on water, at least a quarter
  on dry ground). `PlacementGrid::fits(rect, footing)` decides; `Placing::on(Footing::Shore)` carries
  it, and the controller's click and the overlay's ghost both read it. A road's route goes round the
  water. Tests: `placement` (a land building and a shore building over a coast, a road round a bay)
  and `controller` (a click puts a harbour down on the shore and not inland or at sea, a house not
  on the water); `liman --test` puts a harbour and a house along its coast.
- ~~**No bridge could be placed.**~~ **Closed** (Sovereignty's bridge, 2026-12-06). There was no
  ground for one (dry at both ends, water between) and no building laid from bank to bank by a
  drag. `Footing::Across { longest }`: the building lies along its longer side, and each of its lanes
  that way runs over dry ground, one stretch of at most `longest` water cells, and dry ground again.
  `Placing::span(kind, width, longest)` is laid by a drag like a line, but as one building:
  `PlacementGrid::span` straightens the drag onto the axis it goes furthest along and cuts it to the
  first water it meets, a dry cell at each end of every lane (a drag started on the water looks back
  for the bank behind it; on a bank running aslant, as far as the lane that reaches furthest), so the ghost shows the bridge that would stand, and red while the pointer is still over
  the water. The controller lays it as a `LineConfirmed` of that one rectangle. Tests: `placement`
  (cut to the river from either bank and from the water; too wide a river, along the bank, into the
  water, onto a building; every lane must cross one stretch) and `controller` (dragged bank to bank,
  nothing laid when released over the water); `liman --test` puts a bridge across its river, and
  none that can cross only 4 m of it, or out to sea.

Left for the game: a ship's turning circle (agents turn on the spot), docking at a building's
water side, and floating (roadmap #17: closed in §C16be).

### C16bc. An army drawn as crowds (2026-12-01, Sovereignty's roadmap #5; `kalabalik`)

~~**Every animated character was posed on the CPU and drawn alone.**~~ **Closed.** A skeleton
posed live costs its clip's sampling, its joints' composition and its skin's upload every frame it
is drawn big enough (`animation_lod` thins only the small and the unseen), and it has a bind group
of its own, so a hundred soldiers were a hundred draws. Sovereignty's 586 units spent 2.9 ms of a
frame posing skeletons. A model root marked `crowd::CrowdAnimation` has its player's clips baked,
once per model file, into skinning matrices at 30 poses a second (`crowd::bake`, computed as a live
skeleton is), uploaded to a storage buffer all its instances share (the skeleton group's new
binding 1; a skeleton posed live binds a one-matrix stand-in there). Each instance only says which
two baked poses it shows and how far between them (`InstanceRaw::skin`, now 176 bytes, written from
its player by `crowd::frame`), and the vertex shaders blend the two rows. Its player's clocks still
run, so clip switches and cross-fades work; a fade is drawn between the nearest baked poses of the
two clips. Not baked, and posed live with a warning: a model driven by a state machine, edited
clips, layers or root motion. Tests: a baked pose is, joint for joint, the one the animation system
gives at that time; a player shows the poses either side of its playhead and the two clips' through
a fade; a crowd model draws the same picture as live, every instance in one draw. `kalabalik`: 400
walking soldiers, 2 draws and 6.7 ms a frame as a crowd, 401 draws and 9.1 ms posed live
(`--test`, Radeon 780M). Sovereignty at 586 units, headless GPU bench: posing 2.9 → 0.3 ms, the
draw's recording 3.7 → 2.1–2.6 ms, a mean frame 23.5 → 17.6–20.4 ms.

### C16bb. A model's bones were entities nobody moved (2026-12-01, Sovereignty's 600-unit bench)

~~**Every bone of a skinned model became an entity.**~~ **Closed.** A glTF's nodes were built into
entities one for one, its skeleton's included — but a skinned model is posed by its `Skeleton`,
never by those entities (a mesh hung on a bone already follows it through `BoneAttachment`, from the
root). They cost every frame's transform propagation and render extraction all the same: at 586
Sovereignty units, about 20 bones each, the game's transform sync took 5.2 ms of a frame and the
render's sync point 11.9 ms. A chain of nodes that are bones and nothing else — no mesh, no node a
game finds by name — now becomes no entities (`gltf_build::bare_bones`); a bone with a mesh or a
named socket under it keeps its chain down to them. Measured after: 1.0 ms and 5.1 ms. Test: a leg of
bare bones gets no entities, an arm ending in a socket keeps all of its.

### C16ba. A frame drawn on the GPU with no window (2026-12-01, Sovereignty's 600-unit bench)

~~**Measuring a game's draw opened a window on the user's screen.**~~ **Closed.** Sovereignty's
bench of 600 units had to open a window to time the draw, and the owner asked for it to run
headless; `HeadlessFrames` runs no GPU and so measures none of the draw, and the renderer's own
headless mode was reachable only from the golden tests. `gizmo::simple::GpuFrames`: the scene built
by the same setup `with_simple_scene` takes, on a headless renderer of the machine's hardware GPU
(a software adapter is refused: it measures nothing a player sees), and each frame the windowed
loop's game part, asset loading, the render stage's sync point and its draw into a texture nobody
sees, submitted and waited for; `GpuFrameTimes` says how long each part took, `capture` reads the
picture back. Serial, not pipelined like the window: a frame costs the sum of its parts. Test: a red
cube before the camera is red in the middle of a captured frame, and every frame reports its parts.
First measure: Sovereignty at 586 units, the sync point 11.9 ms and the GPU 12.3 ms a frame.

### C16az. A straightened route keeps to its road (2026-11-30, Sovereignty's transport measure)

~~**Straightening a route cut its detours onto fast ground.**~~ **Closed.** A* went out of its way
for a road (`set_speed_world`), but `smooth_path_for` dropped every waypoint a clear straight line
could skip, so the walker went straight beside the road at plain speed: Sovereignty measured a
villager on a 100 m stone road no faster than one without. A line is now taken only when it is no
slower than the stretch of route it replaces (each quarter cell over its ground's speed); with no
fast ground the straightening is as before. Test: a road three cells off the straight line — the
straightened route is on it where it crosses the middle, and quicker by half.

### C16ay. A road's way, and a cart's road (2026-11-30, Sovereignty's phase 2: the road tool)

The road tool offers "the shortest valid way" between where a drag starts and ends, and a stone
road speeds a walker by half and a cart by three quarters. Two gaps, closed:

- ~~**A line went straight through what was in its way.**~~ **Closed.** `Placing::route(kind)`: the
  drag's cells are the shortest way between its ends over free cells, side to side
  (`PlacementGrid::route`, A*, the same way for the same ends, bounded by `Placing::ROUTE_LIMIT`); the
  ghost shows it as it is dragged. Test: round a wall by the shortest way; no way through a closed
  one.
- ~~**Fast ground was as fast for every agent.**~~ **Closed.** `NavAgent::road_affinity`: on ground
  of speed `s` an agent moves `1 + (s − 1) × road_affinity` times its top speed. Test: on a 1.5
  road a cart at affinity 1.5 goes 1.75 / 1.5 times as far as a walker.
- ~~**A bonus on every road was not to be had.**~~ **Closed** (2026-12-06, Sovereignty's Mongol
  post roads: "yoldaki tüm birlikler ek +%10 hız"). Affinity scales a road's own gain, so a tenth
  more on every road was a different affinity for each. `NavAgent::road_bonus`: a factor on top on
  any ground faster than open ground, none on open ground. Test: 1.1 is a tenth farther on a 1.25
  and on a 1.5 road alike, nothing off them.

### C16ax. A ribbon along a curve, on the ground (2026-11-30, Sovereignty's phase 2, roadmap #14; `yol`)

Sovereignty's tracks, stone roads, rail beds and bridges are strips a player draws as a few points.
Two gaps, closed:

- ~~**No ribbon along a curve.**~~ **Closed.** `ribbon_data` / `MeshData::ribbon(points, &Ribbon, ground)`:
  a uniform Catmull–Rom curve through the points, resampled every `step` metres, a cross-section
  perpendicular to it at each sample set on `ground(x, z)` (lifted against z-fighting), a skirt down
  from each edge so a slope shows no gap, UVs across 0–1 and along at the texture's own length. The
  ground is the caller's: a heightfield, a flat map, a bridge's level deck.
- ~~**The drawn terrain's height could not be read.**~~ **Closed.** `AssetManager::terrain_height_at`:
  the height of `terrain_triangles`' surface at a point, the same cell, diagonal and plane — so what
  is laid on it sits on the ground as drawn, without a physics world.

`yol --test`: a track and a stone road over hills, every top corner exactly on the drawn ground
(0.0000 m off), every skirt's foot under it, a bridge deck level and 4.7 m over the valley, the
road's texture repeating 66.55 times along its 106.5 m.

### C16aw. Gates, and no walking through walls (2026-11-30, Sovereignty's phase 2: the gate)

Sovereignty's gate lets its owner's units through and stops everyone else's; every cell was ground
for all or for none. Two gaps, closed:

- ~~**No passage for some agents only.**~~ **Closed.** `NavGrid::set_gate_world(pos, key)`: a gate
  cell, open to agents carrying `key` (`NavAgent::pass_key`, a player's or a team's) and closed to
  the rest. `walkable_for`, `find_path_for`, `find_smooth_path_for`, `smooth_path_for`,
  `nearest_walkable_for` and `FlowField::build_for` take the key; the keyless queries see the gate
  closed. The navigation system routes each agent with its key, and keeps a flow field per (goal,
  key). Tests: through the gate with its key, no way with another or none, by A* and by a field; a
  keyed agent walks through, a stranger stays.
- ~~**An agent with no route walked straight through the walls.**~~ **Closed.** With no route at
  all an agent steered straight at its target — through the wall, or the closed gate, in the way.
  It now stands, keeping its target and reporting `route_failed()`.

### C16av. Pieces laid as a line (2026-11-30, Sovereignty's phase 2: the wooden fence)

Sovereignty's fences, walls and roads go down as lines — "the same drag-and-lay as the road tool" —
and the placement rules knew one building at a click. One gap, closed:

- ~~**No line placement.**~~ **Closed.** `Placing::line(kind)`: pressed on a cell and released on
  another, one piece on every cell between them, each sharing a side with the next
  (`gizmo_rts::line_cells`, so a wall has no diagonal gap); the frame returns them as `laid`
  (`LineConfirmed`, taken cells left out; Shift lays another). While the button is held the
  overlay draws a ghost on every cell of the line, green or red each. `Placing::new` for the click
  placement. Tests: the line steps side to side end to end; a drag lays the free cells and ends
  placing; the preview shows one ghost a cell.

### C16au. Networks of places (2026-11-30, Sovereignty's phase 2, roadmap #18)

Sovereignty counts a depot's stock as the town center's only while a road joins them, and plans
cart and rail lines along the network; both ask a graph, not the navigation grid. One gap, closed:

- ~~**No graph helpers.**~~ **Closed.** `gizmo_rts::Graph<K>`: an undirected graph with weighted
  edges over the game's own keys — `add_edge`, `remove_edge`, `remove_node`; `reachable`,
  `connected`, `components`; `shortest` (Dijkstra: length and nodes, equal lines broken toward
  smaller keys). Deterministic: everything kept and walked in key order. Tests: what is connected,
  the shortest line and its tie, a cut road that disconnects and reroutes.

### C16at. A group sent as one (2026-11-30, Sovereignty's phase 2, roadmap #3; `alay`)

A strategy game sends three hundred soldiers somewhere with one click and expects a body of troops
to arrive — fighters in front, archers behind, nobody racing ahead of the slowest — and it pays for
the routes every replan. Written while making `alay` (300 soldiers across a river by two fords).
Four gaps, closed:

- ~~**Every agent going to one place searched on its own.**~~ **Closed.** `FlowField` (`gizmo_ai::flow`):
  one Dijkstra outward from the goal, over the grid's own step costs (roads included), leaving each
  cell's time to the goal; a route is read off it downhill and straightened as A*'s is, and is as
  quick. The navigation system builds one for a goal cell eight or more agents ask for in one frame
  (`FLOW_GROUP`) and keeps the latest eight (`FlowFields`, a resource) until the grid changes.
  Tests: a field's time is A*'s route's from every start; forty agents round a wall, one field.
- ~~**No group.**~~ **Closed.** `NavAgent::set_target_in_group(slot, group_goal, pace)`: each member to
  its own slot, all routed off the group's one field until the slot is in clear sight (judged from
  where the agent stands — from its cell's centre, a line could cut a wall's corner), at the
  group's pace (`speed_cap`, under its own top; an order of its own clears both). `gizmo_rts::formation::{slots, pace}`: rows facing the march, rank
  0 in front, within a rank whoever is furthest along deepest and neighbours side by side (nobody
  crosses another's way), the slowest member's speed.
- ~~**An idle agent was a post.**~~ **Closed.** `NavAgent::yielding()`: an idle agent steps aside
  — across the walker's way, not ahead of it — for agents with somewhere to go that touch it, and
  walks back to where it arrived once none does. Without it the first soldiers at their slots walled
  in 85 of the 300 behind them. Test: one steps aside and comes back; one that does not yield stays.
- ~~**Avoidance could exceed an agent's top speed.**~~ **Closed.** When no velocity was free of every
  neighbour, the solver's least-bad one could be faster than the top it was given (2.83 m/s at a
  pace of 2.6); it is clamped.

`alay --test`: 300 soldiers, one field, the fastest at the pace (2.60 m/s), all 300 at their slots
in 90 s, the front rank 13.6 m ahead of the archers. The order's frame takes ~15 ms (the field and
300 routes); every other AI frame is under 6 ms.

### C16as. Ground that is faster to cross (2026-11-30, Sovereignty's phase 2, roadmap #13)

Sovereignty's roads (a track +25 %, a stone road +50 %) have to draw routes to them and speed up
whoever walks them. One gap, closed:

- ~~**Every walkable cell was the same ground.**~~ **Closed.** `NavGrid::set_speed_world(pos,
  speed)` (and `speed_at`, `speed_at_world`): a route counts a cell's time as its length over its
  speed — step costs are now 100 straight and 140 diagonal over the speed stepped onto, the octile
  estimate over the fastest ground there is, so routes stay quickest (and on plain ground exactly
  what they were) — and an agent's top speed is its `max_speed` times its cell's speed. Tests: a
  route detours three cells to take a road three times as fast; an agent on speed-2 ground covers
  twice the distance.

### C16ar. Where things are, without a body (2026-11-30, Sovereignty's phase 2, roadmap #4)

A strategy game asks "the nearest enemy within 10 m" every step for every unit, and its units are
not physics bodies, so the broadphase's `SpatialHash` (keyed by body) could not answer. One gap,
closed:

- ~~**No spatial query for plain points.**~~ **Closed.** `gizmo_rts::PointGrid<K>`: points on the
  ground with the game's own key, bucketed in square cells; `within` (in key order) and `nearest`
  (with a filter, ties by key). Deterministic — cells visited in a fixed order, ties by key — so a
  lockstep simulation can use it. Measured (`cargo bench -p gizmo-rts --bench spatial_bench`):
  600 units, the grid rebuilt and each asking for its nearest enemy within 10 m, 99 µs a step.

### C16ap. A built model's parts, found by their material (2026-11-29, Sovereignty)

Sovereignty draws its units as skinned models placed by `GltfModel`, and tints the part made of
the `player_colour` material with its owner's colour. One gap, closed:

- ~~**A built model's mesh entities could not be told apart.**~~ **Closed.** The import kept each
  primitive's mesh and material but dropped the material's name, and the entities a model is
  built into carried no name: a game could only guess the part from its mesh key's `_p<n>`
  suffix. A primitive is a `GltfPrimitive { mesh, material, material_name }` now, and
  `spawn_gltf` and a `GltfModel` name each primitive's entity after its material (`EntityName`).

### C16ao. Workers that stop where they are sent (2026-11-29, Sovereignty)

Sovereignty's villagers walk to a tree or a berry bush, work it, and carry the load to the nearest
drop-off — so where a unit stops matters to the metre: short of the door, and it waits there for
ever. Six gaps, all closed:

- ~~**A route ended on its destination cell's centre.**~~ **Closed.** `find_smooth_path` ended on
  the centre of the cell holding the destination, so an agent stopped up to half a cell's
  diagonal from where it was sent — 1.4 m on the game's 2 m grid. The route ends at the point
  asked for now (its cell is open, or there is no route).
- ~~**An agent at rest sent a short way counted as arrived without a step.**~~ **Closed.** The
  anti-stall rule took any agent under 0.2 m/s within 2.5 arrival radii of a waypoint as having
  reached it — and an agent that has just been given an order is that slow too. It needs no
  progress for half a second now (`stuck_timer`), and the stall count belongs to one order: it is
  reset while an agent has no target, so a stop after being stuck does not carry over.
- ~~**`debug!` and `trace!` events were printed and kept as `[INFO]`.**~~ **Closed.** The logger
  had three levels; `GIZMO_LOG=debug`, set to chase a problem, buried the info lines among
  per-step detail that looked just like them. `LogLevel` has `tracing`'s five now, the console
  prints `[DEBUG]` and `[TRACE]`, and the editor's console dims them and counts them with info.
- ~~**`steering_force` did not bound acceleration.**~~ **Closed.** `seek` and `arrive` return a
  velocity error (`desired − velocity`), which the navigation system integrated as an
  acceleration: every agent closed on its desired velocity with a one-second time constant
  whatever its `steering_force`, and the separation term, added with a weight of 1.5, counted the
  current velocity twice. The system now blends desired *velocities* — the route's
  (`seek_velocity`, `arrive_velocity`) plus the neighbours' push (`separation_velocity`) times the
  weight, capped at `max_speed` — and turns toward the blend by at most `steering_force · dt`
  (`steering::approach`). A villager at 12 m/s² reaches 2.2 m/s in 0.18 s instead of about a
  second. The old functions stay, for steering by hand.
- ~~**Agents on one point, moving alike, walked off together.**~~ **Closed.** Avoidance's
  overlapping case parts two agents along `w = relative velocity − relative position / dt`; for
  two on one point moving alike that is zero, and the fallback was +X for both — so they kept
  overlapping and slid +X, away from their target, off the edge of the grid (a squad trained at one
  door). `avoidance::Neighbour::before` (the crowd's order) breaks the tie: one goes +X, the other
  −X.
- ~~**When an agent replanned depended on its entity id.**~~ **Closed.** After a forced replan an
  agent's next scheduled one falls at its own phase of the replan interval, and that phase came
  from its entity id — which depends on everything else spawned and despawned in the world.
  Sovereignty's 10-minute match ended with 7 villagers instead of 11 once hit sparks were drawn:
  a unit's route was replanned a step earlier, from another point. `NavAgent::with_phase_key`
  spreads them by a key the game owns (its simulation id); without one, by the entity id as
  before.

### C16an. Balance edited while the game runs (2026-11-29, `canli_veri`)

`demo/src/bin/canli_veri.rs` is a cube whose colour, size and spin come from a RON file; save the
file in an editor and the cube changes without a restart. Written for Sovereignty's balance data,
which a designer tunes by playing. `canli_veri --test` writes a temporary file, changes it, breaks
it and fixes it, without a window. One gap, closed:

- ~~**A game's own data could not be reloaded while it ran.**~~ **Closed.** `AssetWatcher` reloads
  textures and shaders; nothing watched a game's files. `gizmo::app::hot_data::HotData<T>` holds
  the files and the game's own loader (the engine does not know the format) and runs it again when
  they change. A refused file leaves the last good value and keeps the message (`error`) for the
  game to show; a change is read only once the files hold still for two polls, so an editor that
  saves in two writes is never read half-way. `poll_resource` polls it as a resource, logs, and
  sends `DataReloaded<T>`. Polling, not file-system events, because the editors that save through
  a temporary file and a rename are exactly the ones events miss.

### C16am. The forty-third game: states and events (2026-11-17, `kurye`)

A courier taking packages across a square before their time runs out — eight a round, three
strikes and it is over, SPACE starts again. One plugin, like `sapan`, built on what no game had
used yet: **states** (`Baslik → Yolda → Bitti → Yolda`, each entered by a hook that builds its own
entities and marks them `DespawnOnExit`) and **events** (`Teslim` and `Gecikti`, written by the
system that sees the package reached or late, read by three others: the score, the next package,
the flash). Its `--test` plays two rounds: 8 delivered, no strike, the package order and the score
agreeing in both, and the second round starting with exactly the entities of the first.

- ~~**Events were read only in a window.**~~ **Closed 2026-11-17.** Only the windowed `App`'s
  `add_event` rotated queues, and only the ones it named: under `HeadlessFrames` and the headless
  `App` no reader saw anything (this game's `--test` could not have counted a delivery), a plugin
  could not register an event type that anything rotated, and `PlayLoop` rotated the physics queues
  itself — twice a frame for a game that had also asked for `CollisionEvent`, losing every batch.
  The world rotates its registered queues (`World::update_events`), and every runtime's frame calls
  that once, first (`an_event_a_plugin_registers_reaches_its_readers_in_headless_frames`).
- ~~**A plugin could not make a state or an event type.**~~ **Closed 2026-11-17.** `add_state`,
  `on_enter`, `on_exit` and `add_event` were `App`'s only; the plugin's `AppLike` has them now.
- ~~**A chain's elements had to be single systems, and a group took no condition.**~~ **Closed
  2026-11-17.** `(steer, (clock, reach).chain(), (count, next, flash), finish).chain().run_if(..)`
  did not compile: a chain of a chain, a chain of an unordered group, and a condition on a group
  were all missing. Any element of a chain or `add_systems` is now a group — a system, a chain, a
  tuple — and a group's `run_if` is asked once per run, its answer holding for the whole group
  (`a_chain_of_groups_runs_each_group_after_the_one_before`, `a_groups_condition_is_asked_once_per_run`).
- ~~**`Local` was not in the prelude.**~~ **Closed 2026-11-17.**

### C16al. The forty-second game: written as a plugin (2026-11-17, `sapan`)

A launcher knocking crates off pedestals, three waves — and **the first game in Bevy's shape**: no
`update` hook at all, the whole game one plugin (`Sapan`) with a `Startup` system that builds the
scene with `Commands`, `Update` systems that aim and fire (`run_if` stops them when it is won), an
**exclusive system** (`fn(world: &mut World)`) in the chain that counts and despawns knocked crates
and builds the next wave, `LifetimePlugin` (exclusive too) clearing the balls, `PhysicsPlugin`
stepping physics. The window and the `--test` run the same plugins; the test adds them to
`HeadlessFrames` and plays them with an empty hook. 18 crates, 20 shots, at most 5 balls in the air
and none left at the end.

- ~~**`with_simple_scene` and `PhysicsPlugin` stepped physics twice.**~~ **Closed 2026-11-17.** The
  simple scene's hook stepped physics by the frame's time itself; the plugin steps it on the fixed
  schedule. Together a ball fell 19.5 m in a second instead of 4.9 — in the window only, since a
  `--test` runs the plugin and not the hook. `air_drag` and `bounce` ran this way. `PhysicsPlugin`
  now leaves `PhysicsSteppedBySchedule` in the world; the hook does not step physics when it is
  there, and `FixedPhysics::advance` warns once
  (`a_physics_plugin_on_a_simple_scene_steps_physics_once`: hook alone, plugin alone and both, 4.9 m).
- ~~**A plugin could not be written from the prelude.**~~ **Closed 2026-11-17.** It exported `Plugin`
  but not `AppLike`, which `Plugin::build` takes.
- ~~**A plugin spelled out what an app says in a word.**~~ **Closed 2026-11-17.** Adding a system was
  `Update.with_schedule(parts.world, parts.schedule, parts.update_schedule, |s| s.add_systems(..))`
  through `parts_mut`; the trait object now has `add_systems(label, systems)` and
  `insert_resource`, as `App` has (methods of `dyn AppLike`, so `Plugin` stays object-safe).

### C16ak. The forty-first game: platforms keyed in the timeline (2026-11-17, `tirman`)

A side-on course whose ferry over a pit and lift to a ledge are not movement code but the engine's
**keyed animation** — a `KeyedAnimationPlayer` and a translation track each, what the editor's
ANIMATION tab keys with ◆ — and whose lamp pulses on a property track (`PointLight.intensity`). The
first game to use keyed animation at all. Its `--test` waits for the ferry, stands on it without
walking, rides the lift and reaches the flag.

- ~~**An animated platform left its passenger behind.**~~ **Closed 2026-11-17.** The animation
  writes the platform's `Transform`; the physics took a kinematic body to move by its `Velocity`
  alone, and `platform_carry` reads the floor's velocity — so a platform keyed in the timeline
  jumped to each frame's pose with none, and the player stood still and fell into the pit (0.06 m
  carried, 9 falls in a minute). A kinematic body moved outside the step — by an animation, a
  script, the game — is now carried there by the step from where it left it, as if to a
  `KinematicTarget` (`RigidBody::pose_driven`), and stops once it arrives; `FixedPhysics` cuts the
  move across a frame's steps as it does a target. 3.80 m carried, no fall, the flag in 16.8 s.
  Tested in `gizmo-physics-rigid`'s `kinematic_target` too (on the pose exactly, the move's velocity,
  then still; a board tilted by its `Transform` rolls a ball downhill), each failing with it taken out.

Everything else worked the first time: the clips loop with a dwell at each end (a repeated key), the
lift carries the player up, and the property track pulses the lamp through `HeadlessFrames`. The
`--test` also saves the course in the scene format and plays it again from the file in a fresh
world: the same 16.8 s, 3.80 m carried, no fall.

### C16aj. A game as an Android app (2026-11-05, `demo-android`)

The browser ran the games on a phone; a game a player installs is an APK. `scripts/android-apk.sh`
builds one (`pinbol`), and on a Redmi Note 12 Pro it installs, opens full screen, takes the touch
flippers, and survives being sent to the background. What stood in the way, all closed (CHANGELOG):

- ~~**No way in.**~~ An Android app starts in `android_main(AndroidApp)` and winit builds its loop
  only from that handle; `gizmo_app::android::set_app` hands it to `App::run`.
- ~~**The C++ runtime was not linked**~~ (`meshopt`): the library did not load.
- ~~**Six bind groups asked of a driver that allows four.**~~ The render path a target takes is a
  cfg of its own now, `gizmo_forward_only`, and Android takes the browser's.
- ~~**Back from the background to a black screen.**~~ The surface is let go on `suspended` and
  made again on `resumed`.
- ~~**A HUD the wrong size on a phone; sticks under the navigation bar.**~~ **Closed.** `DisplayScale`
  makes screen text, UI pixels and stick radii logical pixels; `SafeArea` reports the covered edge.
  A game has to read `SafeArea` itself: the layout does not apply it (only `nisanci` does).
- ~~**A game's files had no way into an APK.**~~ **Closed 2026-12-07** (Sovereignty, phase 6). The
  games here compile everything in; a game with data and models on disk had nothing to read on a phone.
  `android::mount_pack` mounts a `vfs` pack from the APK's `assets/`. Two things it then found: every
  model failed to import (`gltf_compat::import` went back to the disk for an uncompressed file), and
  nothing after `App::run` reached logcat (the console subscriber was installed there too). Both closed.
  On the Redmi Note 12 Pro (Adreno 618) every crowd character then drew flattened across the ground:
  the driver read the baked poses' `mat4x4` array in a storage buffer wrongly. Read as `vec4` columns
  now, and a test keeps matrices out of the phone's storage buffers. Closed.
  Starting a match then killed the app (ANR): the sun coming in had the forward path build every
  pipeline again in the frame, 11 s on that phone. Closed: only the lit ones, off the frame.
  ~~The pack is held in memory whole (77 MB of models for Sovereignty, each GLB carrying its atlas).~~
  **Closed 2026-12-29.** A mounted pack is a list of what is in it, and a file is read where it lies when it
  is asked for: from the APK, from a file on disk (`vfs::mount_pack_file`), from the browser's copy, or from a
  source of the game's own (`vfs::PackSource`). An 80 MB pack mounted takes 1–2 MB in an Android emulator,
  and in Chrome adds nothing to a game's memory where it had added 154 MB.
- **Open:** one APK per game (`pinbol`, `nisanci`), each a host crate; `aarch64` only. (The CI `android` job builds, lints and uploads the APK; the render budget
  is 1280 × 720 pixels' worth, four times the browser's.)

### C16ai. A game on a phone, in the browser (2026-11-05, `pinbol` in `demo-web`)

The first game to run in the browser: `demo-web/?oyun=pinbol` runs `games::pinbol::app()`, the
same game the desktop binary runs, with touch flippers (two `VirtualButton`s over the halves of
the screen). Its `--test` lays a finger on the left half headlessly and checks the left flipper
rises. What getting there found:

- ~~**An absolute root UI node was not sized by its insets.**~~ **Closed.** `top: 0, bottom: 0`
  and no height gave a root 0 px tall (taffy lays a root out with no containing block); the
  touch buttons were 640 × 0. `stretched_root` sizes it between its insets.
- **A game could not run in the browser without moving house.** `demo-web` is a library and
  cannot reach a binary in `demo/`; a game that is to run in both lives in `games/` now, with an
  `app()` both hosts call. `pinbol` moved first; `nisanci` followed on the same day
  (`?oyun=nisanci`, two touch sticks).
- ~~**A touch control made on the first touch missed that touch.**~~ **Closed 2026-11-05.** A
  `VirtualStick`/`VirtualButton` claimed only a finger landing on it, and one made in answer to a
  touch has no box until layout runs, so `nisanci`'s sticks never got the first touch. On its first
  frame with a box a control now also takes a finger already down inside it that nothing holds;
  `nisanci --test` lays a first finger on the left stick and checks the player moves.
- ~~**No font in the browser.**~~ **Closed** (the project's call, made 2026-11-05: carry one).
  The web has no system fonts to borrow (`load_system_font` is always `NotFound` there), so text
  fell back to the synthetic face, ASCII only — every Turkish letter in a HUD missing on a phone.
  `gizmo-renderer`'s default-off `bundled-font` feature carries **Noto Sans Regular** (SIL Open
  Font License 1.1, `assets/fonts/OFL.txt`, 621 KB) and `default_font` uses it when the machine
  lends none; `demo-web` turns it on. Every letter of the Turkish alphabet has a glyph in it
  (`text::bundled` test).
- **Then run on a real phone** (Redmi Note 12 Pro, Android 13, Chrome 156, over `adb`: the page
  served locally through `adb reverse`, screenshots with `screencap`, the console through Chrome's
  DevTools protocol, touches with `input tap/swipe`). It drew nothing at first; five engine gaps
  stood between it and a game, all closed (CHANGELOG): the canvas held at 1280 × 720 CSS pixels,
  the first `Resized` lost to the async renderer init, a landscape-only render cap, pointer
  positions in the wrong pixels (every touch missed), and a console flooded at TRACE. Plus the
  game's own camera looking the wrong way. Now the table fills an upright screen, Turkish text
  draws, a tap launches the ball and a held left half raises the left flipper.
- ~~**A HUD line ran off a narrow screen.**~~ **Closed 2026-11-05.** Screen and pinned text wrapped
  only at `\n` or a fixed `max_width`; it now wraps at the room the window leaves it (CHANGELOG).
- ~~**Speckled rendering on the phone.**~~ **Closed 2026-11-05.** Rainbow noise on the bumpers,
  a quad of it on the table, rails patched in other objects' colours, flicker while playing; the
  desktop browser drew the same build clean. `gizmo_cluster_index` took the whole
  `SceneUniforms` by value (17 040 bytes) and Adreno 618's compiler (driver V@0502) miscompiled
  the lit fragment shader around the copy; it takes the five fields it reads now (CHANGELOG). A
  test fails any shader function that takes more than 1 KB by value.

### C16ah. State keyed by a raw entity id (2026-11-05, an audit after `sarmasik`)

The ECS hands a despawned entity's id to a later spawn, and much of the engine keeps state by the
raw `u32` (or `BodyHandle`, which is one). `sarmasik` found the first case (C16af: a dead body's
joints tied to the next body on its id); an audit of everything else that keeps state by id
across frames found four more. No production code registers a despawn hook, so nothing outside
the ECS is told an entity went. The free list is first in, first out, so these show in quiet
scenes or when it has run dry.

- ~~**Contacts and trigger overlaps.**~~ **Closed.** The contact cache is keyed by the pair's ids:
  a body born in a trigger on a dead body's id was told `Persisting` and never `Started`, and in a
  solid contact took the dead body's warm-start impulses. A removed body's pairs leave the cache
  and are reported `Ended` before the next step's own events (`tests/joint_recycled_id.rs`).
- ~~**Streamed textures.**~~ **Closed.** A finished decode was applied to whatever material held
  the id; it now goes only to a material whose `texture_source` is still the requested path.
- ~~**Object motion (TAA, motion blur).**~~ **Closed.** `MotionHistory` handed a new entity the
  previous matrix of the dead one on its id — a frame of motion from there to here. Its slot
  records the generation.
- ~~**UI focus.**~~ **Closed 2026-11-05, with no change to its API.** A menu rebuilt without calling
  `focus` again left the focus on whichever new widget took the old id (highlighted, and Enter
  pressed it). This was priced as needing an `Entity`-based API because the system has no world to
  read generations from; `Query::entity`, added since, is exactly that read. `UiNavigation` keeps the
  handle it saw, and a game focusing a widget it just spawned is still believed.
- ~~**`FighterController::already_hit`.**~~ **Closed 2026-11-05.** A victim on a recycled id was immune
  for the rest of the attacker's move; the list holds handles now (a public field's type changed).
- ~~**Hierarchy links written directly.**~~ **Closed 2026-11-06.** `Parent` and `Children` hold handles
  now, and every walker checks them (C1). `collect_hidden` was hiding a stranger on a dead child's id.
- Checked and safe: character-controller triggers
  (rewritten every step), kinematic targets and soft/cloth/rope coupling (rebuilt every frame),
  drag/drop and text-input focus, rollback restore (generation-checked), editor selection
  (`Entity`, generation included), AI targets (positions), audio (sink ids).

### C16ag. The games as a gate (2026-11-04, `scripts/game-tests.py`)

Fifteen games had a headless `--test` mode and no gate ran one; a CCD fix that day moved
`robot`'s balls onto a path that exposed a 3 cm reach error, found only because the game was run
by hand. `scripts/game-tests.py` now plays every demo with the mode — release, four at a time,
no display (a binary that ignores the flag fails instead of opening a window), a fresh empty
save directory each — in CI's determinism job and the local gate. The games without the mode are
being given one, on `gizmo::simple::HeadlessFrames`: the game's own `setup` on a plain `World`,
its own `update` with an empty `Input`, the deferred commands applied after every frame and the
simple scene's defaults added, as the windowed loop does. Since 2026-11-05 **all 36 games** have
one (86 s for the lot, four at a time). What turning them into tests found:

- ~~**A kinematic body driven once a frame moved in jerks.**~~ **Closed.** `KinematicTarget`
  is reached in the next step, so a four-step frame made the whole move in its first step at four
  times the speed. A ball on a board starting to tilt (surface rising at 1.8 m/s) was thrown up at
  5.2 m/s; `FixedPhysics::advance` now spreads the target over the frame's steps: 1.74 m/s.
- ~~**Two of `labirent`'s three levels could not be won.**~~ **Closed.** A hole is a whole
  missing tile and a ball cannot roll across one; in levels 2 and 3 a hole cut every way to the
  goal. Found by the autopilot's path search; the test now checks every level has a path.
- ~~**`pinbol`'s ball could be stuck in the launch lane for good**~~ — rolled back in, it was
  still counted as launched. **Closed.**
- ~~**Tweens, typewriters and the screen fade moved only when a frame was drawn.**~~ **Closed.**
  They were advanced inside the draw path's `prepare_frame`, and game logic waits on them (`zindan`
  takes the stairs when its fade has gone dark, `mucevher` moves on when its gems' tweens end).
  `systems::render::advance_frame_clocks` is the one function the draw path and `HeadlessFrames`
  both call.
- ~~**A 2D scene could not be built without a renderer.**~~ **Closed.** A `SpriteImageId` came only
  from `load_sprite_rgba`, which needs a GPU. `SpriteImageId::placeholder(n)` names no image and
  draws nothing (`zindan`).
- ~~**`poligon`'s player walked at twice his speed**~~ (10 m/s for a 5 m/s controller): the game
  still drove the character controller once a frame after `FixedPhysics` had started driving it
  every step. **Closed.**
- ~~**`pist`'s AI could be held against a barrier for the rest of the race**~~ — it backed off
  0.6 m and drove back in. **Closed** (2 s at full throttle). The three-car race itself passed
  here and failed on CI, a car rolled over: cars hitting cars diverge from machine to machine
  (same-platform determinism), so the test drives one car, at three frame rates.
- Not engine gaps, but what a headless loop must do, all in `HeadlessFrames` now so no game's test
  can forget one: apply the deferred commands (fracture despawns through them — `vinc` reported 0
  pieces where 9 broke); insert the scene's physics world (`labirent`'s ball never moved); add the
  game's plugins and run their schedules (`nisanci`'s sparks piled up to 537 without
  `LifetimePlugin`); put `Input` in the world and advance `Time` before them (`UiPlugin`'s systems
  stop the frame without `Input`); end the frame with `Input::begin_frame`.
- Measured and not a gap: `kopru`'s single row of hinged beams carries the ball, as a sagging
  chain (86 % of the joint threshold); `komutan`'s twelve charging at fourteen equals lose, the
  game wants tactics; `zindan`'s autopilot dies on level 2, it attacks everything it sees.

### C16af. The thirty-sixth game: ropes taken and let go (2026-11-04, `sarmasik`)

`demo/src/bin/sarmasik.rs` crosses a chasm on four ropes hanging from the ceiling: hang, pump,
let go, catch the next in flight. Each grab pushes a `Joint::rope` into `PhysicsWorld::joints`
at the length the player is from the anchor, each release takes it out — the first game to make
and break joints while it plays. `sarmasik --test` opens no window: the autopilot pumps and lets
go when the flight lands within reach of the next rope; across in 14 s, three grabs, the rope
never more than 2 mm past its length. One gap, closed:

- ~~**A body on a recycled id inherited the dead body's joints.**~~ **Closed 2026-11-04.** Physics
  knows a body by its raw ECS id, and the ECS hands a despawned id to the very next spawn. Despawn
  a roped body and spawn another before the next step — what restarting after a fall does — and
  the new body took over the old row, joints and all: spawned 15 m away, it was pulled 5 m toward
  the dead body's anchor in a second. The ECS bridge now records each id's generation; an id that
  comes back under a new one is a new body, and the old one is removed with its joints.
  `tests/joint_recycled_id.rs` (red with the bridge's check taken out).

### C16ae. The thirty-fifth game: a fast ball and flippers (2026-11-04, `pinbol`)

`demo/src/bin/pinbol.rs` is a pinball table — gravity tilted 12°, a 5 cm CCD ball, two kinematic
flippers swung by `KinematicTarget` at 25 rad/s, three bumpers that kick. `pinbol --test` opens
no window: an autopilot flips for a minute (11 flipper hits, 1100 points, the ball never leaves
the table through a wall; 6 hits before the kinematic fix in C16ag, which also showed that a ball
rolling back into the launch lane was stuck there for good). One gap, closed:

- ~~**A CCD body touching a wall was held by it.**~~ **Closed 2026-11-04.** Under 1 mm the
  speculative contact took its normal from the approach direction itself, so a ball resting a
  hair from the rail and rolling *along* it under gravity got a contact pointing straight back up
  the slope, and stopped: the first ball hung on the launch-lane rail, normal (0, 0.978, −0.208).
  A lone CCD ball on a slope rolled 9 % short the same way, its own floor taken as being in the
  way. The normal is now the surface's own, measured a little past it along the approach.
  `tests/ccd_touching.rs` (0.025 m and 0.665 m before, against ~1 m free).

The same change moved `robot`'s balls, and its autopilot for the first time asked for a tip
inside the arm's minimum reach (|upper − lower| = 0.2 m, folded over the root) — 3 cm missed.
`solve_two_bone_ik` documents that it folds to that reach; the game's `clamp_reach` clamped only
the outer one, and now clamps both (0.000 m again).

### C16ad. The thirty-fourth game: inverse kinematics (2026-11-04, `robot`)

`demo/src/bin/robot.rs` is a two-bone arm on a pedestal pushing balls into a pocket — the arm's
two capsules are kinematic bodies driven by `KinematicTarget`, posed every frame by
`solve_two_bone_ik` (elbow up, so the arm passes over the balls and only the tip comes down).
`robot --test` opens no window: the autopilot sinks all five in 24 s, the tip never further than
0.000 m from where it was asked to be. The engine's IK had no user at all before this.
**No gap found.** One note made where the next person will read it: `rolling_friction` is
combined by geometric mean like the sliding coefficients, so a ball with it on a table without it
rolls forever.

### C16ac. The thirty-third game: a ragdoll in flight (2026-11-04, `topcu`)

`demo/src/bin/topcu.rs` is a cannon that throws a ragdoll (`RagdollBuilder::create_humanoid`) at
rings on the ground; where it comes to rest scores. `topcu --test` opens no window: one ballistic
shot at 40°, 14.9 m/s — lands 1.3 m short of the 25 m target, tumbles 8.6 m on, at rest
(0.07 m/s) within eight seconds; joints at most 6 mm apart in flight and impact. One gap, closed:

- ~~**The stock humanoid was born apart**~~ — nine of ten joints open at spawn (the shoulders by
  18 cm), the lower arms inside the torso: every ragdoll snapped and kicked on its first step, and
  the one in the barrel shook before it flew. Each bone now sits where its joint's anchors meet;
  `spawn_ragdoll` warns about one that does not (`tests/ragdoll_spawn.rs`).

### C16ab. The thirty-second game: soft solids (2026-11-04, `jole`)

`demo/src/bin/jole.rs` is a tower of jelly blocks dropped from a swinging crane — `SoftBodyMesh`
blocks on a rigid platform and on each other. `jole --test` opens no window: four blocks dropped
when the crane is centred, five seconds to settle — 2.83 m tall (2.80 m upright), none fallen,
the fastest node 0.12 m/s at the end. Six gaps, all closed:

- ~~**A dropped block exploded**~~ — one explicit 1/60 s step for a material that needs thirty.
  `SoftBodyMesh::stable_substeps`; the system sub-steps every body together.
- ~~**A resting block sank into the floor**~~ (0.33 m in 10 s) — the sweep ignores moves under
  1e-5 m and nothing put a node that was inside back out. It is put on the surface now.
- ~~**A node leaving the floor was held on it**~~ while its velocity climbed — a surface the node
  moves away from was taken as a hit.
- ~~**A jelly fell through a jelly**~~ — `soft_contact`: out through the face it is falling
  through, Coulomb friction (without it a stacked block slid 0.8 m in 5 s and fell off), the move
  and the impulse shared by inverse mass. Choosing "the nearest point" or "the shallowest face"
  failed on blocks built on one grid (nodes on corners and in side planes); a push made in one go
  blew an off-centre stack apart — at most 5 mm a call.
- ~~**No way to build a block, and the hand-built one was non-conforming**~~ —
  `SoftBodyMesh::block` (Kuhn split); `cpu_physics` used five tetrahedra a cube, which leaves
  half the inner faces unmatched, and `damping = 5.0`, which adds speed.
- ~~**A soft body was not drawn**~~ — `soft_body_mesh_system`, both paths.

*Observation, not a gap:* jelly towers are wobbly. Four blocks dropped from 0.6–1.2 m stand; from
1.6 m they topple; six can lean over within a second. The game drops from 1 m.

### C16aa. The thirty-first game: what water carries (2026-11-04, `kayik`)

`demo/src/bin/kayik.rs` is a motorboat race through six buoy gates on a lake — the boat, the
buoys and the lake a `FluidZone`, a side gust every few seconds rolling the boat. `kayik --test`
opens no window: three minutes of autopilot with a gust every four seconds — all six gates, the
hull 35 % under (Archimedes says 35 %), never tipped past 6°, the buoys at the surface. Two gaps,
both closed:

- ~~**Water carried a body at the wrong depth and never righted it**~~ — the push acted only
  while the body's origin was inside the zone, as one force at the centre of mass: a density-300
  box floated half under instead of 30 %, a tipped hull stayed tipped, a spinning one barely
  slowed. Buoyancy and drag are now summed over a 3×3×3 grid of cells, each at its own point
  (`tests/buoyancy.rs`).
- ~~**A steady push was a different push at every frame rate**~~ — the force accumulators are
  emptied by each step and a game writes them once a frame; under `FixedPhysics`, 10 N for a
  simulated second gave 5.0 m/s at 30 fps and (with `+=`) 24.0 at 144. `ExternalForce`, applied
  on every step while it is on the body (`tests/external_force.rs`).

Not a gap, a limit the game works around: a zone's drag is the same in every direction and has
no term of its own for turning, so a hull slides sideways as easily as forward and its roll dies
slowly (~8 % a second). The game adds a keel (sideways damping) and bilge keels (roll damping)
through the same `ExternalForce` — what a hull's shape does, which a zone does not know.

### C16z. The thirtieth game: a car on terrain (2026-11-04, `arazi`)

`demo/src/bin/arazi.rs` is a checkpoint race over generated hills — `VehicleController` (wheel
rays through the broadphase) on the heightfield collider `golf` brought in, the first time the two
were driven together. `arazi --test` opens no window: two minutes of autopilot, all five
checkpoints, the body's centre 0.66–1.50 m above the ground throughout. **No gap found.**

### C16y. The twenty-ninth game: an authoritative server (2026-11-04, `kovala`)

`demo/src/bin/kovala.rs` is tag on the client-server netcode: the server moves everyone and
chooses who is "it", three bots run on it, a client predicts its own runner, reconciles with the
server and interpolates the others. `kovala --test` opens no window: a server and two clients over
127.0.0.1 for five seconds — ~300 reconciliations each, largest correction exactly 0, the other
runner seen at most 0.58 m behind (100 ms of interpolation delay at 5 m/s). The first game on that
half of `gizmo-net`. Five gaps, all closed:

- ~~**The facade could not reach `client_server`**~~ — `network` enabled rollback only. Feature
  `network-client-server`.
- ~~**No wire format, no send/receive**~~ — a game needed `renet` and a serializer of its own.
  `encode`/`decode`, `NetworkServer::{clients, send, broadcast, receive}`,
  `NetworkClient::{is_connected, send, receive}`.
- ~~**No message carried what reconciliation needs**~~ — the ack and the state came apart, and
  the state was keyed by entity index. `ServerMessage::PlayerState`.
- ~~**A game could not send its own data**~~ — `ClientMessage::Custom`, `ServerMessage::Custom`.
- ~~**`UdpTransport` took anyone's datagrams**~~ (rollback, found on the way) — only the peer's.

Not changed: the reference `server/` binary still sends `InputAck` and an entity-keyed
`WorldStateUpdate`; it moves no players, so there is no per-client state for it to send.

### C16x. The twenty-eighth game: a net that holds things (2026-11-04, `file`)

`demo/src/bin/file.rs` is fruit falling into a net you slide left and right — a `Cloth` pinned on
its edges, moved by moving its pinned nodes, holding rigid bodies through the two-way coupling.
`file --test` drops ten fruit two seconds apart onto a still net: all ten caught. One gap, closed,
and one left open:

- ~~**Cloth damping was hard-coded and next to none**~~ (1 % a second) — a fruit kept bouncing at
  its arrival speed. `Cloth::damping` (the net uses `0.05`).
- ~~**Open, measured:** a fruit lying in the damped net still rises and falls ~5 cm — "the
  coupling's own limit cycle"~~ — **misdiagnosed, measured 2026-11-04.** The 5 cm was the fourth
  second only. Over fifteen seconds the ball's per-second height range on the test hammock at
  `0.05` goes 19.4, 12.2, 4.6, 3.2, 1.6 … 0.2 (tenth second), 0.0 cm (thirteenth): a slowly
  damped ~2 Hz bounce, not a cycle, and at `0.99` it decays too (19 → 7 cm by the fifteenth).
  Two fixes were tried for a cycle that was not there, and neither is kept: paying the body for
  the projection's displacement (`−m·Δx/sub_dt`, counts the node's momentum twice), and letting
  each node's impulse update the body's velocity inside the cloth sub-steps (made it *worse*:
  4.6 → 7.5 cm in the fourth second at `0.05`, because the collider still does not move within
  the step, so a body seen rising keeps being met by nodes the projection pushes back down).
  `a_damped_hammock_settles_the_ball` now asserts rest in the tenth second.

### C16w. The twenty-seventh game: cloth (2026-11-04, `makas`)

`demo/src/bin/makas.rs` hangs a curtain — a `Cloth` component, swung by the engine's physics step
— with a red region to cut out by dragging the mouse; cuts remove the links the blade crosses, and
whatever is no longer connected to the rod falls. `makas --test` opens no window: an octagonal cut
around the red region, three seconds — all of it detached and 1.5 m down, 95 % of the rest still
hanging. One gap, closed:

- ~~**A `Cloth` in the world was never drawn**~~ — no draw path knew the type, and the cloth kept
  no grid width. `surface_triangles` + `cloth_mesh_system` in both draw paths.

~~Still open, and the reason this is a cutting game rather than a net or a trampoline: cloth is
**one-way** — it drapes over rigid bodies and pushes nothing back.~~ **Closed the same night**
(`Cloth::step_coupled`): a hammock holds a 1 kg and a 5 kg ball. What is open now is damping —
the cloth has next to none, so a ball keeps bouncing on it at about its arrival speed.

### C16v. The twenty-sixth game: a crowd (2026-11-04, `karinca`)

`demo/src/bin/karinca.rs` is an ant colony: 600 `NavAgent`s walk between a nest and food piles;
the player drops walls (every agent re-routes on that frame) and new piles. `karinca --test` opens
no window: 40 s with a wall across the colony from 10 s to 25 s — 748 pieces carried, the longest
AI frame 1.6 ms. Two gaps, both closed, measured with a 100 × 100 crowd probe before the game was
written:

- ~~**A crowd's route searches ran on one thread**~~ — 1000 agents given a target on one frame
  cost 44 ms; in parallel, 8.4 ms.
- ~~**An unreachable target was searched for every frame**~~ — 4000 agents on a cluttered grid
  put ~950 searches into every frame. A failed search waits for the schedule now, and
  `NavAgent::route_failed()` lets the game pick another goal (this one does).
- ~~**Routes were staircases of cell centres**~~ — found later the same night; straightened
  (`find_smooth_path`), the colony's 40 s haul went from 748 to 1198.

### C16u. The twenty-fifth game: rules written in Lua (2026-11-04, `yilan`)

`demo/src/bin/yilan.rs` is snake with every rule in `demo/assets/scripts/yilan.lua`; the Rust side
builds the board and the HUD and calls the facade's own `PlayLoop::step` — the step the editor's
▶ and an exported game take. `yilan --test` opens no window: the script plays itself and the board
is checked (score 17, exactly 3 + score segments, all with a mesh and a colour). The first game
whose logic is a script. Four gaps, all closed:

- ~~**`entity.spawn` returned nothing**~~ — a script could not name what it had made. It returns
  the reserved id during `on_update`.
- ~~**Nothing a script spawned could be seen**~~ — no mesh or colour call. `set_mesh`, `set_color`.
- ~~**The host could not read a script's values**~~ — `get_global` / `set_global`.
- ~~**A script could only come from a file**~~ — `load_script_source`.

~~Left: `on_entity_update` ran without the world, so `spawn` there returned `nil`~~ — closed the
same night: `update_entity_in` gives it the world, and the play loop calls that.

*(2026-12-10: the rules are `demo/assets/scripts/yilan.rhai` now — scripting moved from Lua to
Rhai, which builds for the browser and Android. `entity.spawn` is `entity::create`, since Rhai
reserves `spawn`; `update_entity` takes the world, and `update_entity_in` is gone. `yilan --test`
still scores 17 with 20 segments.)*

*(Later the same day, the whole game became the script — four more gaps, all closed:)*

- ~~**A script could not place a camera, light the scene or write on the screen**~~ —
  `camera::add`, `light::sun`, `ui::text` / `ui::set_text`, answered by the play loop.
- ~~**A script could not aim anything**~~ — `entity::look_at`, held to `Camera::looking_at`.
- ~~**What a script made was never drawn**~~ — it had a mesh and a material and no `MeshRenderer`,
  which the asset loader adds only beside a material it builds from a `MaterialSource`. Found by
  looking at a frame: the board the script now built was missing too, and so had the snake been
  since the game was written — the `--test` counted the mesh and the colour, not what the draw
  reads. `entity::set_color` now brings one; the `--test` counts drawable segments. `kirici`'s
  bricks, paddle and ball had the same gap.

*(And then into the browser, `demo-web/?oyun=yilan` — the first script the web build plays. The
game is `games/src/yilan.rs` and `games/assets/scripts/yilan.rhai` now, one game for both hosts.
Two more gaps, both closed:)*

- ~~**A script could not see a finger**~~ beyond the first one's stand-in as the mouse, which does
  not say where a drag began — `input::touches`.
- ~~**A script did not know the window's shape**~~, so a portrait phone cut the board's sides off —
  `ui::window_size`; the script steps its camera back until the board fits.

Measured in headless Chrome, with keys at density 1 and with a finger at density 2.75. Chrome's own
phone emulation is no guide to text sizes: it says the density is 2.75 and still gives the canvas's
device-pixel box in CSS pixels (393 for a 393-wide page), so text came out 2.75 times too large
there; with the real density (`--force-device-scale-factor=2.75`) the box and the text are right.

### C16t. The twenty-fourth game: a landscape (2026-11-04, `golf`)

`demo/src/bin/golf.rs` is three holes of golf on a generated hilly course: aim with the mouse,
hold the button for power. The course is built in memory — `AssetManager::terrain_triangles`
draws it, `gizmo::systems::terrain_collider` collides it — and `golf --test` opens no window: an
AI plays the three holes (10 strokes) while every step measures how far the ball sinks into the
ground (at most 6 mm). The first game on terrain; no demo used `Terrain` before. Two gaps, both
closed:

- ~~**A terrain collided as a flat box**~~ at half its tallest hill — the code called it "a crude
  stand-in". A heightfield of the same samples now, and the mesh split along its diagonal (the
  other diagonal was used, so even the right collider and the drawn surface disagreed inside
  every sloped cell).
- ~~**A generated terrain needed a heightmap file**~~ — `Terrain` takes a path and the mesh was
  built inside a function that needs the GPU device. The triangle list and the collider can now
  be built from samples in memory.

### C16s. The twenty-third game: saving what you built (2026-11-03, `atolye`)

`demo/src/bin/atolye.rs` is a building sandbox — click a column to stack a block, F5 writes the
level, F9 brings it back — and the first game to use the engine's scene format as its save.
`atolye --test` opens no window: it builds 30 blocks, saves, clears, loads and compares each
block's place, colour, collider and mesh; all 30 come back. One gap, closed:

- ~~**No way to save part of a world**~~ — `SceneData::save` writes everything, camera and HUD
  included (each load would add another camera), and the struct is `#[non_exhaustive]`, so a
  game holding `serialize_entities`' output could not build a `SceneData` from it except by
  assigning a `default()`'s fields one by one, joints left out. `of_entities` (with the joints
  inside the set) and `instantiate` (re-pointing them) now.

Observation, not a gap: a block is ~1.7 KB of RON — every component writes every field,
defaults and `RigidBody`'s force accumulators included.

### C16r. The twenty-second game: two players over a network (2026-11-03, `itis`)

`demo/src/bin/itis.rs` is a two-player shove match on `RollbackSession`: two pucks on a square
arena, three falls wins. It runs locally (two sessions in one process over a `LoopbackTransport`
with 4 ticks of lag), over UDP (`--port/--peer/--player`), or as `itis --test`, which opens no
window: two sessions over a lossy, laggy link, one starting 40 frames late, 1500 ticks of random
play — both end on the hash and score of the same match played in one world. The first game on
`gizmo-net`. Four gaps, all closed:

- ~~**The peer that started first stayed ahead for good**~~ — the session never waited, so a late
  start put every remote input past the rollback window. `try_advance` holds the leader.
- ~~**Game state did not roll back**~~ — only the `PhysicsWorld` did; a goal scored on a
  prediction stayed on the board. `with_state` snapshots the game's state with the world, and a
  `StepRule` runs after every step, re-simulated ones included.
- ~~**Inputs were applied in opposite orders on the two peers**~~ — local first, so any rule that
  depended on order came out differently. Player-id order on both now.
- ~~**A session over `LoopbackTransport` could not be a `World` resource**~~ — its queues were
  `Rc<RefCell<_>>`. `Arc<Mutex<_>>` now.

Also found: `cargo test -p gizmo-net` with default features did not compile (an ungated test).

### C16q. The twenty-first game: breaking things (2026-11-03, `vinc`)

`demo/src/bin/vinc.rs` is a demolition game seen from the side: a crane hook driven left and
right (`KinematicTarget`), a 300 kg ball on a 6.5 m `Joint::rope`, and a building of 32
`Breakable` blocks to bring down to a fifth in 45 s. `VINC_OTO=1` pumps the swing unaided and
wins at about 31 s with 27 of 32 down, 7 of them shattered. Three gaps, all closed:

- ~~**A `Breakable` never broke in a game**~~ — nothing ran `physics_fracture_system`, neither
  `FixedPhysics` nor `PhysicsPlugin`. The facade's physics step runs it now.
- ~~**Debris was invisible, immortal and scaled twice**~~ — bare sphere-collider bodies with no
  geometry, the block's `scale` copied on, `debris_lifetime` read by nothing. Each piece carries
  `Debris` (its Voronoi cell), is drawn in the broken body's material, has scale one and expires.
- ~~**`draw_line` went nowhere in a simple scene**~~ — there was no `Gizmos` resource, and no word
  about it; the rope was not drawn. The simple scene inserts an empty one.

Tuning note, not a gap: the ball's hit on a block is about 160 N·s, so a 250 N·s threshold only
toppled blocks; the game uses 90.

### C16p. The twentieth game: pushing things (2026-11-03, `kapi`)

`demo/src/bin/kapi.rs` is a top-down box puzzle: three rooms, each door a kinematic body
(`KinematicTarget`) that sinks into the floor while every pressure plate of its group is pressed —
by a crate pushed onto it (`PhysicsWorld::overlap_shape` on the plate's box) or by the player
standing on it. `KAPI_OTO=1` solves it unaided, three crates onto three plates and out. Two gaps,
both closed:

- ~~**A character could not push anything**~~ — every collider was level geometry to it; a 10 kg
  crate stopped it like a wall. `CharacterController::push_force` (400 N) pushes the dynamic
  bodies its sweep hits, capped at walking speed.
- ~~**A character stopped at a trigger, and no trigger saw a character**~~ — the sweep treated
  `is_trigger` colliders as solid, and a character without a `RigidBody` is not in the physics
  world, so `trigger_events()` never named it. Triggers are out of the sweep now, and
  `CharacterController::triggers` lists the ones it is inside.

### C16o. The nineteenth game: being seen (2026-11-03, `gizli`)

`demo/src/bin/gizli.rs` is a top-down stealth game: guards patrol a warehouse on `NavGrid`, each
casting a vision cone that is rebuilt every frame from rays against the walls (a `MeshData`), and
suspicion fills while the player is inside one with nothing in between. Four gaps, all closed:

- ~~**A replaced `MeshData` was never drawn**~~ — read once, on the first frame without a `Mesh`.
  Re-uploaded on change now, the old upload released (the game path never garbage-collects).
- ~~**An agent sent to its own cell never arrived**~~ — an empty route skipped the arrival check.
- ~~**A `RigidBody` without a `Collider` stood still silently**~~ — not simulated; warned now.
- ~~**Two `Ray` types, no conversion**~~ — `From` both ways.

### C16n. The eighteenth game: time while closed (2026-11-03, `bostan`)

`demo/src/bin/bostan.rs` is a garden idle game: plant a crop on a plot, wait, harvest, sell, buy
dearer seeds and a watering upgrade. Planting times are wall-clock and saved, so closing the game
does not stop the garden and the next launch reports what ripened. Two gaps, both closed:

- ~~**No wall clock.**~~ **Closed.** `gizmo_core::time::unix_time()`; `SystemTime::now` panics on
  `wasm32-unknown-unknown`, so the obvious code worked natively and crashed in the browser.
- ~~**Colours from a palette came out washed.**~~ **Closed.** The engine's colour slots are linear;
  `Color::hex` / `rgb8` take numbers literally. `Color::srgb` / `srgb_u8` / `srgb_hex` decode.

`SaveData` with a `serde` struct holding a vector of enums, `Display::Grid`, `ProgressBar` and
`Clicked` worked on the first try.

### C16m. The seventeenth game: a structure of joints (2026-11-03, `kopru`)

`demo/src/bin/kopru.rs` is a bridge builder: beams drawn between grid nodes become bodies, nodes
become breakable ball sockets, a 120 kg ball tries to cross, and each beam is coloured by its
joints' load. Three gaps, all closed:

- ~~**A joint's load could not be read.**~~ **Closed.** `Joint::last_force` / `last_torque` /
  `load()`, the numbers the thresholds are compared with (a sleeping pair keeps its last value).
- ~~**Fixed, hinge and ball-socket joints broke at half their `break_force`.**~~ **Fixed.** Their
  point constraint skipped its linear rows below 0.1 mm of error; a hanging 10 kg read 196 N.
- ~~**A despawned body's joints caught the next owner of its id.**~~ **Fixed.** Joints go with
  their body.

*Open, measured:* the truss's joint forces run above a hand calculation — ~5 kN under its own
weight where the top chord should carry roughly 2.6 kN, and ~16 kN with the 1.2 kN ball at
midspan. Neither more joint iterations (10 → 40) nor beam damping changes it. **Separated:** a
statically determinate two-bar wall bracket (5 kg bars, 50 kg at the tip) reads within ~3–6 % of
the member forces statics gives (`joint_load.rs` asserts 8 %), so neither the measurement nor a
determinate solve is off — the excess belongs to this truss's four pinned supports, which make it
indeterminate. Two things measured on the way and not asserted: with 0.1 kg bars (500:1 against the
weight) the bracket reads ~30 % low and never settles, the sequential-impulse mass-ratio limit; and
its readings swing about ±15–18 % around statics at every iteration count from 2 to 80 over a
2.5 s window, while the tip's sway falls with iterations (2.2 → 0.5 mm) — an earlier note here
said 40 iterations swung more (±25 %) than 10 (±3 %), which was ten steps' worth of samples, not a
property. The game sets its threshold to the forces it sees (30 kN).

### C16l. The sixteenth game: cars (2026-11-03, `pist`)

`demo/src/bin/pist.rs` is a three-car, three-lap race on a stadium track: the engine's own vehicle
model (`VehicleController` — suspension, Pacejka tyres, automatic gears), static barriers, a chase
camera, and a top-down minimap in the corner. Three gaps, all closed:

- ~~**Cars did not move under `FixedPhysics`.**~~ **Fixed 2026-11-03.** The fixed-step driver ran
  the rigid step only; vehicle, character and fighter controllers ran only in
  `GameplayPhysicsPlugin`, which nothing adds. A throttled car moved 8·10⁻¹² m in 2.5 s. Each step
  runs the controllers first now.
- ~~**A minimap blacked out the main view.**~~ **Fixed.** Any camera with a viewport switched the
  frame to the split-screen path, which skipped cameras without one — the primary included. The
  primary camera without a viewport is the full-target base now; a higher-order viewport draws
  over it.
- ~~**A car was four hand-written corners.**~~ **Closed.** `VehicleController::four_wheeled(track,
  wheelbase, radius)`, which also sets the tuning's track and wheelbase to where the wheels are —
  this game had left them at the defaults.

Not engine gaps, recorded so they are not re-chased: the opponents' driving is simple (aim at the
next point, slow for the sharpness two to four points ahead, back off a wall) and loses time on
the barriers; a 28 m turn holds about 60 km/h before the tyres let go, which is physics.

### C16k. The fifteenth game: units under a box (2026-11-03, `komutan`)

`demo/src/bin/komutan.rs` is a small real-time strategy skirmish: drag a box to select units,
right-click the ground to march them (a square formation around the point), and they fire at
enemies in range. Twelve blue against fourteen red; `NavGrid` routes all twenty-six round the
rocks. Three gaps, all closed:

- ~~**No world-to-screen projection.**~~ **Closed 2026-11-03.** The cursor had a ray into the
  world, the world had no way back to the screen — and a box selection has to project the units,
  a health bar has to know the pixel over its unit. `pointer::world_to_screen` /
  `Camera::world_to_screen` (`None` behind the camera; split-screen viewports honoured).
- ~~**The cursor ray came from a stale camera position.**~~ **Fixed.** It read the camera's
  `GlobalTransform`, a frame behind in game code (the origin, for a camera spawned this frame);
  found when `world_to_screen`'s example projected nothing. It reads `world_position` now.
- ~~**Agent separation was hard-coded.**~~ **Closed.** 1.5 m and a weight of 1.5 for every
  agent; a 1.2 m formation was pushed apart on arrival. `NavAgent::with_separation(radius,
  weight)`.
- ~~**Every strategy game would write this selection code again.**~~ **Closed 2026-11-29.** The
  box, the click, health bars over units and the order on a right click were 200 lines of
  `komutan` that the next strategy game (Sovereignty) needed whole. They are the `gizmo-rts`
  crate — the rules, pure and tested without a window: Shift to add, a double click for a kind,
  control groups, armed commands, a placement grid — and `gizmo::rts`, which feeds them from the
  mouse and the camera and draws rings, bars, the box and a placement ghost. `komutan` runs on it;
  its `--test` now drags a box with the mouse and gives the order with a right click.

### C16j. The fourteenth game: a road that never ends (2026-11-03, `kosucu`)

`demo/src/bin/kosucu.rs` is a three-lane endless runner: switch lanes, jump the low barriers, slide
under the beams, take the coins; the speed climbs from 43 to 122 km/h and the best distance is
saved. The road is spawned ahead in 30 m chunks (a parent with ~25 children) and despawned behind
with `despawn_recursive` — the autopilot run spawns and kills ~75 entities a second, and the
process held 89 MB for three minutes. Swipes (`Input::swipe`), `Fog`, `SaveData`, `ScreenFade` and
synthesised sounds worked on the first try. Two gaps:

- ~~**The sky that lights the scene could not be set.**~~ **Closed 2026-11-03.** The game made the
  background and the fog a pale blue, and its gold coins came out grey: what a surface reflects and
  the ambient it gets came from the preset's baked sky, which no setting reached. `Renderer::sky`
  (row in §B).
- ~~**A child spawned this frame has no world position yet.**~~ **Closed 2026-11-03.** Its
  `GlobalTransform` is the default until propagation runs after the update, so a collision test
  against fresh obstacles would read them at the origin — where the player starts (caught while
  writing it; the first draft read local `Transform`s and kept its chunk roots at the origin).
  `world_matrix(world, entity)` / `world_position` walk `Parent` and compose this frame's
  `Transform` fields; the chunks sit at their own z now and the game reads them through it.

### C16i. The thirteenth game: a board that tilts (2026-11-03, `labirent`)

`demo/src/bin/labirent.rs` is a marble maze: tilt the board (keys or stick) and roll a real
dynamic ball between the walls, past the holes, to the green square; three levels, best times
saved. The board is one kinematic body whose collider is all its floor tiles and walls. Four
things, one of them a crash:

- ~~**A kinematic body could not be driven to a pose.**~~ **Closed 2026-11-03.** A game knows where
  the board should be, the body moves by its velocity, and under a fixed-step driver a velocity
  computed from the frame time turns it by the wrong amount (a frame runs 0–N steps).
  `KinematicTarget::new(position, rotation)`: each step sets the velocity that arrives in that step
  — what rests on the body is carried — and lands the body on the target exactly.
- ~~**No multi-part collider constructor.**~~ **Closed.** `Collider::compound([(Transform,
  Collider), …])`.
- ~~**A compound crashed the physics next to a CCD body.**~~ **Fixed.** The speculative contact
  passed it to GJK whole (debug panic; a zero support point in release). Kinematic bodies turn CCD
  on, so this board hit it on its first step.
- ~~**A ball on tile seams** lost half its speed~~ **Closed.** A box part's edge contact on a plane
  another part holds with a face contact is dropped (1.01 → 2.03 m of the slab's 2.21 m, CCD ball,
  two seconds). The last 8 % turned out not to be the seams: it was the **landing** — one
  speculative contact whose zero gap was written as `-0.0`, which the solver's `< 0.0` test reads
  as a resting contact, so it got friction at the ball's centre and stopped its slide down the
  slope dead. Strictly negative now, and speculative contacts carry no friction: 2.23 m. Two wrong
  guesses on the way, both recorded: "the speculative contact near a seam" (it fired once, at the
  start) and "its below-1 mm normal fallback" (changing it changed nothing). The game turns CCD
  off anyway, which its speeds allow.

### C16h. The twelfth game: things on screen that move (2026-11-03, `duello`)

`demo/src/bin/duello.rs` is a card duel against the computer: mana that grows each turn, a hand
refilled to five, cards dragged onto a portrait to play them (attacks on the opponent, shields
and heals on yourself), an opponent that plays back one card at a time. Everything is UI, and
everything moves (and a symbol needed a second font): cards slide from the deck into the hand one after another, follow the pointer
while dragged, fly to their target and fade when played, spring back when dropped in the wrong
place, and the rest of the hand slides over to close the gap; a hit portrait shakes. Two things:

- ~~**UI boxes could not be animated.**~~ **Closed 2026-11-03.** `Tween` moves a `Transform`; a
  UI box's place is its `Style`, recomputed every frame. `UiTransform { translation, opacity }`
  (after layout, children follow, hit testing follows, opacity inherited) and `UiTween` to ease
  it, on real time, with `Tween`'s own curves (`Ease`, moved to `gizmo-math` for it). The hand's
  slide is the FLIP pattern: set the new `inset`, set the translation to old − new, tween it to
  zero.
- ~~**A character the font lacks drew as a box.**~~ **Closed 2026-11-03.** The shield ⛨ is not in
  DejaVu Sans. `Renderer::add_font_fallback(face)`: a chain of faces tried per character; `duello`
  adds Noto Sans Symbols.

### C16g. The eleventh game: drag and drop (2026-11-03, `birlestir`)

`demo/src/bin/birlestir.rs` is a merge garden made of UI alone: a 6×5 field, **Üret** plants a
seed (energy that refills on a `Timer`), two equal things dragged together become the next stage,
orders on the right pay for a stage dropped on them, a bin takes what is not wanted, and the field
is saved. Four things:

- ~~**A drop could not be found.**~~ **Closed 2026-11-03.** The dragged item follows the pointer,
  so it is what is under the pointer; everything beneath reads `Interaction::None`, and the game
  had to hit-test every slot's box itself, minding layers, clipping and the item. `DropTarget`
  (`hovered_by`, `dropped`) and `Drag::over` / `dropped_on`: front layer first, then the innermost
  of nested targets; clipped, sizeless, and the dragged subtree never count. Four mutations, four
  failing tests.
- ~~**A slot painted over its own item.**~~ **Fixed 2026-11-03.** Boxes on one layer came out in
  archetype order; slot and item are in different tables. Tree order now (parent, then children
  in `Children` order).
- ~~**The UI does not scale with the window.**~~ **Closed 2026-11-03.** A field laid out for
  1280×720 did not fit the 472×492 window a tiling window manager gave it: `Val::Px` was always a
  window pixel. `UiScale::fit(w, h)` (or `fixed(k)`), a resource: layout in layout pixels, `Node`
  in window pixels, labels on boxes scaled with them. Four conversions, four failing mutations.
- ~~**No tooltip.**~~ **Closed 2026-11-03.** The game built its own — an absolute node moved to
  the pointer every frame, `Display::None` when nothing was hovered, the pointer divided by the
  `UiScale` by hand. `Tooltip::new(text)`: shown after resting `delay` seconds, drawn by the facade
  in the element's own font, kept in the window; focus alone, a press, leaving or empty text hide
  it. Tested in logic and on the GPU.

- ~~**No grid layout.**~~ **Closed 2026-11-03.** The six-column field was a wrapping row whose
  width was six cells and five gaps — the column count lived in that arithmetic. `Display::Grid`
  with `GridTracks::repeat(6, GridTrack::Px(84.0))`; taffy's grid had been compiled in and
  unreachable. Not modelled: named lines and areas, `minmax()`, auto-fill, `grid_auto_flow`.

### C16f. The tenth game: a world made of tiles (2026-11-03, `zindan`)

`demo/src/bin/zindan.rs` is a turn-based dungeon crawler: rooms and corridors generated per level,
a step per input (held, it walks on — `move_axis` + `HoldRepeat`), monsters that close in once they
see you, gold, stairs down behind a `ScreenFade`, health in a `ProgressBar`. Its world is one
`Tilemap`, drawn in one call. One thing was missing:

- ~~**A tile could not be tinted.**~~ **Closed 2026-11-03.** Fog of war — lit where you see,
  dim where you have been, dark elsewhere — is the first thing a tile game wants, and a `Tilemap`
  had one colour for the whole map: the game's first version drew a dimmed copy of every tile into
  the tileset. `Tilemap::set_tint(x, y, colour)` / `tint` / `clear_tints`, multiplied on top of the
  map's colour; a map that never tints allocates nothing for it, and a white tint on an untinted
  map does not either. Tested on the multiply, an untinted neighbour, the tint staying with its
  cell when the tile changes, and the clear; not applying it fails it.

(It also first hid out-of-sight monsters by moving them far away; `IsHidden` already hides
sprites, so it uses that.)

### C16e. The ninth game: time from the music (2026-11-03, `ritim`)

`demo/src/bin/ritim.rs` is a four-lane rhythm game: notes fall to a line, press the lane's key (or
its on-screen `VirtualButton`) as they cross it. The music is synthesised (120 BPM: kick, hi-hat,
bass) and the notes sit on its beats — so the game has to know where the *music* is, not where the
frame clock is: notes timed by the frame clock drift from what the speaker plays by the output
latency, every dropped frame and every stall, and the drift adds up.

- ~~**The playing position of a sound could not be read or moved.**~~ **Closed 2026-11-03.**
  rodio's players know it; the engine did not expose it. `AudioManager::position(id)` (seconds of
  the sound), `seek(id, secs)` and `duration(name)`.
- ~~**No sound in the engine could seek — and nothing said so.**~~ **Closed 2026-11-03.** The
  hardware test for `seek` went down three layers. The `Muffle` low-pass every sound is wrapped in
  did not forward `try_seek`; under looped sounds, rodio's `repeat_infinite` buffers its input and
  the buffer cannot seek; and decoders built with `Decoder::new` on a cursor do not know their
  length, so symphonia refuses random access. And rodio's `Player::try_seek` returns `Ok` when its
  feedback channel closes — the first hardware run "passed" with nothing moved. Now `Muffle`
  forwards the seek and clears its filter memory (no click from the old history), loops are the
  engine's own `Looping` source (decodes the same `Arc`ed bytes again at the end, wraps a seek into
  the sound's length), and every decoder is built through one `decode` that states the length and
  seekability. The proof is device-free — the decoder itself seeking in `Looping`'s test, the
  filter's memory in `Muffle`'s — because the hardware test cannot tell a real seek from rodio's
  `Ok`; it stays as the end-to-end check. Dropping the wrap or the memory reset fails them.

### C16d. The eighth game: animations in sequence (2026-11-03, `mucevher`)

`demo/src/bin/mucevher.rs` is a match-3 puzzle: swap two neighbours (drag, or click then click),
runs of three clear, the rest fall, new gems drop in, cascades chain. Its whole flow is
animations played one after another — swap, swap back or clear, fall, look again — and that needed
nothing new: a small state machine waiting on `Tween::is_finished`. One thing was missing:

- ~~**A tween could not wait.**~~ **Closed 2026-11-03.** Gems falling column by column, a moment
  apart, meant counting the start by hand. `Tween::with_delay` and `ColorTween::with_delay`: they
  hold, take their start **when they start** (not when added — something may have moved the entity
  meanwhile), and spend the part of the frame past the delay on themselves. Tested on both; taking
  the start at once, or dropping the remainder, fails them.

### C16c. Touch (2026-11-02)

~~**A finger did nothing.**~~ **Closed 2026-11-02.** The windowed loop had no `WindowEvent::Touch`
arm, so on a phone — the browser build runs on one — or a touchscreen laptop nothing could be
pressed at all, and `demo-web`'s canvas let the browser take a finger for a pan or a pinch anyway.
`Input::on_touch` records each finger (`Input::touches`: id, position, start, this frame's delta,
`just_started` / `just_ended`), and the **first finger down drives the mouse**: it places the cursor
without a flick in `mouse_delta`, holds the left button, drags the cursor and releases on lift — so
`Clicked`, `pointer_over_ui`, `gizmo::pointer` and every game written for the mouse work under a
finger unchanged. A second finger never takes the cursor over mid-gesture; focus loss lifts every
finger. `demo-web`'s canvas sets `touch-action: none`. Tested in `gizmo-core` without a device
(tap = click, a one-frame tap is not lost, drags, only the first finger is the mouse, focus loss,
an old recording without touches loads); removing the emulated press, letting every finger take
the mouse or skipping the per-frame roll each fails them. **Not yet tried on a real touchscreen.**
~~Still missing: gestures (pinch, swipe).~~ **Closed 2026-11-03:** `Input::pinch()` (the distance
between the first two fingers now over a frame ago), `two_finger_pan()` (their average delta) and
`swipe(min_px)` (a finger lifting at least that far from where it landed — distance, not speed).
Tested on spread, close, one finger left, a pan, a swipe, a short one, and a drag that came back;
measuring the pinch against the current distance, counting a lifting finger as down, or a finger
still down as a swipe each fails them. `kale` zooms with the wheel or a pinch and pans with two
fingers, and now places a tower on the **release** — on the press, every two-finger gesture began
by dropping one, since the first finger is the mouse.

~~**Two thumbs could not play.**~~ **Closed 2026-11-03.** Only the first finger drives the mouse, so
nothing built on `Interaction` could follow a second one — and a twin-stick game needs two.
`gizmo::ui::VirtualStick` and `VirtualButton` read `Input::touches` directly: each **claims the
finger that lands on it** and follows it until it lifts, even out of its box; a finger already
holding one control is never claimed by another; a tap inside one frame is a press and a release.
A stick is floating (centred where the thumb lands), `y` up like a gamepad's, clamped to the unit
circle; the engine draws its knob. With no fingers on the screen they answer to the mouse.
Tested with two fingers at once, landings outside and slides over, and the mouse; dropping the
`y` flip, releasing on leaving the box, or ignoring the fingers each fails them. `nisanci` grows
two sticks on its first touch (move; aim and fire) and stops taking the emulated mouse as fire.

### C17. Music that changes (2026-11-02, `menu`)

~~**No fades, and a game's own `AudioManager` was never ticked.**~~ **Closed 2026-11-02.**
`AudioManager::update` — which collects finished sounds and applies a moved bus or master gain to
the ones still playing — had one caller, the opt-in 3D audio system. A game that inserted its own
manager (every demo with sound) leaked a sink and a mixer route per sound played, and the menu's
volume button reached only sounds started after it. And there was no way to change a sound's
volume over time, so a menu-to-level music switch was a cut. Now `gizmo-app`'s frame loop calls
`AudioManager::tick(frame_dt)` on the resource every frame; `fade_to(id, factor, secs)`,
`fade_out(id, secs)` (stops at the end) and `crossfade(from, name, secs)` (the new track looping
on the music bus from silence). The fade is its own factor in the mixer's composition, so the 3D
system rewriting a spatial sound's volume each frame, or a slider moving mid-fade, does not undo
it. Tested on the mixer without a device (linear, lands exactly, survives volume writes, stops
once, reverses without a jump); the loop's half on hardware. `menu` has music, crossfaded by
Start.

---

## D. Game-path / editor-path asymmetries

`render_parity` exists precisely to catch these. It was **red on one for two days** and is green
again as of 2026-08-24. Recording the whole set, because they are one family:

1. ~~**`alpha_cutoff` is known to the game path only.**~~ **CLOSED 2026-08-24.** The editor draw
   path never learnt it: it built its instances without the threshold and chose its bucket from
   `is_transparent` alone, so a pierced fence was solid in the viewport and pierced in the game.
   Measured before the fix — **11 654 of 16 384** pixels that every texel's alpha said should have
   been discarded — by `a_cut_out_material_cuts_in_the_editor_viewport`, which is binary by
   construction: a white texture and albedo alpha 0.3 against a 0.5 cutoff means *everything* is
   under the threshold, so the correct frame is empty. The fix is the threshold on the instance and
   `draws_blended` made `pub`, because "which bucket" is a decision and two loops answering it
   separately is exactly what `gizmo-renderer::routing` exists to prevent. `render_parity`'s
   inventory went green with it, and the workspace suite with it: **244 binaries, 2 470 tests, 0
   failures** — the first fully green run since `05fcbff7` on 2026-08-22.
2. ~~**`RenderStats` (draw calls / triangles / instances) is filled by `gizmo-studio` only.**~~
   **CLOSED 2026-11-02**, with its consumer: `default_render_pass` publishes it per view, counted
   as the editor counts (one draw call per batch with camera-visible instances, triangles × their
   instances, shadow-only casters excluded; GPU memory sampled about once a second), and
   `many_cubes` — which had to infer its batch count from how it built the scene — now shows the
   engine's: `1 draw call · 7443 instances · 89316 triangles` at frame 120. `render_parity` had
   declined this as "stats with no consumer"; the demo is the consumer, and the entry is gone.
   Tested: three cubes sharing a mesh and material read `(1, 3, 36)`, and counting the
   shadow-only fourth fails the test. Under split screen it holds the last view drawn.
3. ~~**The grid pipeline is editor-only.**~~ **CLOSED 2026-11-02.** `route(Grid)` is forward
   now (`instance_flag` 1.0, `skips_deferred`), `is_grid` rides the game path's batch key and draw
   item, and the forward pass binds `grid_pipeline` for it ahead of the unlit branch. Before, a
   grid material drew in the game as a plain opaque PBR plane — measured in `infinite_grid`.
   Tested from above: the lower half of the frame has 0 sharp edges for a PBR plane and 166 for
   the grid; dropping the forward branch sends the grid to the unlit pipeline and back to 0. The
   editor still hides its grid in play mode; a game that puts one in its world gets it drawn.
4. ~~**`Material::emissive` is dead in the deferred path.**~~ **CLOSED 2026-11-02.** The
   G-buffer read emissive from the *material uniform* (which only glTF loading fills) and added it
   to the 8-bit albedo — lit, and clamped at 1 — while game code writes the per-instance field,
   which only `baked_lit.wgsl` read; the forward shader read neither. Now the G-buffer has an RT5
   (`emissive`, `Rgba16Float`, 44 bytes per sample in all) carrying the instance's emissive plus
   glTF's factor × texture, and the lighting pass adds it unlit, in HDR, before fog; the forward
   shader adds the instance's too. Measured on a black cube with no light in the scene (centre
   red, emissive 0 / 1 / 4): opaque 6.0 / 231.3 / 251.8, transparent 0.0 / 231.6 / 251.9 — the two
   paths agree, and 4 reads brighter than 1. The lighting pass ignoring RT5, the forward shader
   ignoring the field, and the emission clamped to 1 each fail the test. A glTF emissive is
   therefore brighter than before (no longer multiplied down by lighting, no longer clamped).
5. ~~**`vignette` is reachable only through the `PostProcess` component.**~~ **CLOSED 2026-08-23.**
   The `Renderer` fallback struct had no such field, so a camera without the component was stuck
   with `PostProcessUniforms::default()`'s **0.25** — a vignette it never asked for and could not
   switch off. `Renderer::vignette_intensity` now exists and the fallback branch reads it; the
   default is still `0.25`, so **no pixel changed** — the value merely became reachable.

   Verified in `color_grading`, one capture batch, size-checked: component `vignette = 0`
   gives corner/centre **1.095** and fallback `renderer = 0.0` gives **1.095**; component `0.9`
   gives **0.608** and fallback `0.9` gives **0.608**.
6. ~~**Vertex colour is read only by `baked_lit.wgsl`.**~~ **CLOSED 2026-11-02:** the G-buffer
   multiplies albedo by it at face value — `baked_lit.wgsl`'s rule, and since 2026-11-02 the
   forward shader's too, which used to rewrite a near-black colour to white (un-painting a surface
   authored black).
   Every engine primitive and uncoloured import is white already, so only meshes that colour their
   vertices change — and they now look in the game as they did in the editor. Tested on a
   red/green/blue triangle under a white PBR material (red corner 216.7 146.7 179.5, green 146.3
   217.1 179.6, blue 159.2 159.6 223.5; ignoring the attribute gives three greys of 244). The
   original finding: the attribute is always present — the one
   vertex layout carries it and an uncoloured import is normalised to opaque white — but the
   deferred PBR path never reads it. Measured in `vertex_colors`: on a mesh with red/green/blue
   corners and a white material, `BakedLit` shows a channel separation of **60.6** and `Pbr` shows
   **0.9**. This also closes the loop left open in `deferred_rendering`, where `BakedLit` and
   `Unlit` rendered identically for want of vertex colours.
7. ~~**`with_simple_scene` overwrites every camera in the world.**~~ **CLOSED 2026-08-23.** Its
   update closure wrote the fly camera's position, rotation, yaw and pitch to every entity
   matching `(Transform, Camera)` — no `primary` filter — so a second camera was silently stomped
   each frame. Measured in `split_screen` and again in `render_to_texture`.

   The pose now goes only to the camera `active_camera` names, which is the renderer's own rule
   rather than a second copy of it: "the camera the player flies" and "the camera the frame is
   drawn from" are now the same sentence. The closure was also lifted out as the public
   `gizmo::simple::simple_scene_update` (see item 8), and locked by
   `the_fly_camera_writes_only_to_the_rendered_camera`, which goes red if the filter is removed.
8. **`App::set_update` replaces the update hook; it does not chain.** The builder stored
   `self.update_fn = Some(f)`. So a demo or game that writes
   `.with_simple_scene(..).set_update(..)` — the obvious thing to write when it needs an exclusive
   `&mut World` — silently discards *all four* of the simple scene's per-frame jobs. Found
   2026-08-23 in six of this repo's own demos.

   **Fixed 2026-08-23:** `App::add_update_hook` installs beside the existing hooks (`update_fn`
   became `update_fns: Vec<_>`); `set_update` still clears the list and still warns.

   **And the cost was not what this item said it was.** The `update_hooks` demo measures all three
   forms over 300 frames. CPU physics really stops — a free-falling body descends **0.000** units
   under the trap against ~6.9 either working way. But `TransformSyncSystem` and
   `TransformPropagateSystem` do *not* stop: propagation also runs in `TransformPlugin`'s scheduled
   system and in `ensure_global_transforms` before each draw, so `set_update` swallows one of
   three. What is lost is the hook seeing a current `GlobalTransform` **in its own frame**, and the
   measured signature is a single 2.5-unit step on frame one — exactly the child's distance from
   its parent — as `Mat4::IDENTITY` is replaced by the real pose. The camera is the one job with no
   second home, and it is the one that could not be measured windowless, since `fly_step` reads
   input.
9. **`DespawnAfter` is inert without `LifetimePlugin`**, which is not on by default. The component
   attaches, nothing reads it, the entity never dies, and ~~**nothing warns**~~ — **it warns since
   2026-11-02:** `default_render_pass` calls `lifetime::warn_if_inert` every frame, which logs once
   per world when a `DespawnAfter` / `DespawnBelowY` is attached and the plugin's `LifetimeActive`
   marker is absent. The plugin stays opt-in on purpose: installing it behind a user's back would
   run the system twice for anyone who also adds it. Found in
   `delayed_commands` only because the demo ran the engine's path beside a hand-built one and saw
   the engine side grow 5 → 10 → 15 while the hand-built side drained correctly.

10. ~~**`MaterialType::Skybox` draws nothing in the game path — cause unknown.**~~ **No longer
    reproduces (2026-11-02)**, so it is closed without a named cause: whichever later change fixed
    it did so without knowing. A sky cube around the camera now repaints every colour byte of a
    128² frame (`a_skybox_draws_in_the_game_path`, centre (59, 61, 64) → (243, 249, 252)), and
    `atmosphere` with and without its cube differs in 10066 pixels at frame 90 — all of them sky,
    the light blue of `sky.wgsl` against the deferred environment's orange. The test pins it.
    The original record, measured in
    `atmosphere`: removing the skybox entity changes **0 pixels, max 0**. Every sky pixel comes
    from the deferred environment term. Eliminated as causes: scale (400/100/30/12 all identical),
    `GlobalTransform` present or absent, `Skybox` vs `Unlit` material, inverted vs ordinary cube,
    the far plane (1500, cube at ±200), mesh validity (24 indexed verts, bounds ±1), pipeline
    binding (`forward.rs:115`), face culling (sky pipeline is `cull_mode: None`), alpha (returns
    1.0), depth (`Clear(1.0)` with `LessEqual`) and pass order (forward runs after deferred
    lighting). Other cubes in the same scene draw. **Open question**, recorded with its elimination
    list rather than closed with a guess.

11. ~~**`Material::double_sided` is ignored on a transparent surface.**~~ **Not a defect — the
    source comment was.** `passes/forward.rs` claimed "a transparent double-sided surface is
    single-sided in both paths". Measured in `blend_modes`: a back-facing transparent plane
    renders, and toggling `with_double_sided` gives a bit-identical frame. The `transparent`
    pipeline is built with `cull_mode: None` (and `baked_lit_state(true)` agrees), so transparent
    geometry is never back-face culled — the flag is redundant, not ignored. Comment corrected
    2026-08-23.

A full audit of this family was run (2026-08-23): of `Material`'s shading fields, the deferred
G-buffer honours 6 (albedo, roughness, metallic, anisotropy, clear-coat, subsurface) and ignores
three — `ambient` (**documented** as PBR-path-excluded, intentional), `alpha_cutoff` (item 1, and
its editor half closed 2026-08-24)
and `emissive` (item 4, the only undocumented one). No further silent fields.

---

## E. Suggested order of work

> Sequenced by capability. For the *shape* the surface should take as these land — layered access,
> and the rule that every convenience must name its escape hatch — see `docs/API_DEPTH.md`. Several
> entries below are one unlock away from each other there. Per-pass uniforms — expected to close
> multi-viewport, planar reflections and reflection probes on its own — landed 2026-08-23 as
> `SceneView` and closed the camera half of all three; the shadow cascades and cluster table are
> still shared per encoder, and that is what the three now wait on (A5b, item 3). Multi-viewport
> itself closed 2026-11-01 by a submission per view instead (A5b).

1. ~~**Text / font rendering (A2).**~~ **DONE 2026-08-24, both halves.** `gizmo-renderer::text` —
   fonts, a glyph atlas, layout — a `Text` component in two spaces drawn by one pass both hosts
   call, and `gizmo-ui`'s `Node` + `BackgroundColor` painted from it. Details and the measurements
   are in A2.

   Three things the plan got wrong, kept because being wrong in writing is the useful part:

   - **The component belongs in `gizmo-renderer::components`, not `gizmo-ui`.** `gizmo-ui` sits
     *above* `gizmo-app`, so a `Text` there is invisible to both draw paths. The direction the
     layering allows is the other one — `gizmo-ui` can see renderer types — which is why the
     *bridge* is in the facade and the *component* is in the renderer.
   - **The draw modes did not want the existing `BatchKey`.** A glyph is an instance, not a mesh:
     text is one instance buffer and two draw calls, not a batch per atlas texture.
   - **`BackgroundColor` needed no draw path of its own.** The atlas carries a fully-opaque patch,
     so a solid quad is a glyph quad whose coverage is 1 — same pipeline, same buffer.

   Two constraints the sweep named did hold: the wasm target is a separate CI gate and the
   rasteriser builds there, and the golden render test is the acceptance, because a picture is the
   only thing that can say a glyph landed where it should.

   *Its landing sites were right:* tracked as **M7.6** in `ENGINE.md` §3 (Phase 7) — whose z-index
   and widget halves are still open — and `gizmo-ui`'s own crate docs named the same site,
   *"expect the component set to change when rendering lands"*.

2. **Wire up what already exists.** ~~Cheapest ratio of work to capability in the whole list~~ —
   **and the spatial index turned out not to be** (F1, measured 2026-08-24: wiring it makes the
   frame 90 % slower on a scene with shadow cascades, because their union culls nothing). It is
   wired as an opt-in resource with its conditions documented. **F2 landed 2026-08-24** — the
   probe grid now reaches the deferred lighting pass, measured against the CPU path at correlation
   0.99887. **F3 landed 2026-08-24 too** — water draws through its own forward pipeline, and the
   line that kept it dead was `route(Water)` returning exactly `route(Pbr)`'s answer. That closes
   section F entirely. What remains here is the
   **post-process knobs** (B), which are uniform fields and shader constants that exist but are
   not exposed. **Volumetric's six left B on 2026-08-23** (`VolumetricParams`) and **SSR's eight on
   2026-08-24** (`SsrParams`); all five screen-space effects also gained a reversible `enabled`.
   **Tone mapping's curve selector landed 2026-08-24** (four curves, ACES still the default).
   What remains in B is the narrower end of each table — luminance-Reinhard and the film-emulation
   curves, SSR's step exponent and refinement passes — none of which is code that exists and is
   unexposed; they were never written.
3. ~~**`Visibility`, `Local<T>`, `or_else`, default query filters (C).**~~ **ALL FOUR DONE
   2026-08-24.** Filed as "small, self-contained, each removes a recurring papercut". **Half of
   that held**: two were papercuts, `Local<T>` was a change to the core of the ECS, and the
   `Visibility` entry was simply wrong about what the engine already did. (`Transform`'s direction
   helpers were the first of this group and are done.)

   - ~~**`or_else`**~~ **DONE 2026-08-24** — `or`/`and`/`not` on the typed path, so a combined
     condition keeps its access declaration. Building them found that the typed path had never been
     *callable* with a parameter closure; see C1.
   - ~~**`Visibility`**~~ **The entry was wrong.** `IsHidden` was already the engine's hide, on both
     paths since 2026-08-19, and already a full one. What was missing was inheritance, and that
     landed 2026-08-24. See C1 for the measurements that corrected it.
   - ~~**`Local<T>`**~~ **DONE 2026-08-24** — and it *was* a change to the core of the ECS rather
     than a papercut, exactly as the pricing above said: `SystemParam` grew a `type State` and
     `fetch` a third argument, reaching nine impls, three macro families and four call sites
     outside `gizmo-core`. It is in its own commit for that reason.
   - ~~**Default query filters**~~ **DONE 2026-08-24 — and worth reading C1 for how.** The
     pricing ("seven entry points and an opt-out each") described the surface rather than the
     machinery: seventeen public `Query` methods share one archetype list, so the filter is one
     predicate. The hard question was *which constructor*, the first answer was wrong, and an
     adversarial review caught it before it shipped — filtering `query_unchecked` would have
     blanked the editor inspector, frozen transform subtrees and made physics **destroy** a
     disabled body. C1 carries the four traced consequences, because they are now the justification
     for where the boundary sits.

   With this, **§E's list is closed down to item 6** — the 2-D pipeline, which the list itself calls
   arguably a separate project. Item 2 is closed *as scoped*: everything that existed and was
   unwired is wired, and what B still lists is the narrower end of each table, which was never
   written and so was never in item 2's scope.
4. ~~**Extrusion machinery (A4).**~~ **DONE 2026-08-24** — one feature, 15 shapes, and the count
   held: `create_extrusion` + `create_sweep` over a shared outline module. The part §E did not say
   is where the work was: cap triangulation, which is a fan for a convex outline and ear clipping
   for anything else. See A4.
5. ~~**User materials (A3).**~~ **DONE 2026-08-23** — `MaterialType::Custom(MaterialId)`, a
   pipeline of the game's own, forward. `routing.rs` stayed exhaustive and produced exactly one
   compile error. **And deferred, 2026-11-11:** `MaterialType::CustomSurface(SurfaceId)`, a surface
   the game describes and the engine lights through the G-buffer. "28 of 32 bytes are spent, so a
   custom material cannot bring a target" was true and beside the point: a surface fills the targets
   every lit draw fills. See A3.
6. ~~**2D pipeline (A1).**~~ **The drawing half DONE 2026-11-01** — "largest of all; arguably a
   separate project" turned out to be one component and one pass, because the 2D camera and the
   2D transform stack already existed as an orthographic camera and a plane. What remains is the
   2D *game* layer around it, measured by building one (§C9) — and every item that game listed
   was closed 2026-11-01: the window-fitting orthographic camera, sprite↔collider sizing, the
   sprite-animation component, the tilemap (drawing, culling, collision) and 2D shapes on planar
   bodies.

---

## F. Three subsystems wired to nothing — all three closed 2026-08-24

### F1. The spatial index — wired opt-in, and the cascades decide whether it helps

`RenderAabbTree` is a complete BVH over renderable AABBs: `insert` / `remove` / `retain`,
`query_frustum` / `query_frustum_full_mask` / `query_frusta` / `query_aabb`, a `VisibleSet`
companion, a benchmark suite, an independently-written verification harness
(`tests/visibility_independent.rs`), and `differential.rs`, which exists solely to prove the
indexed path and the linear path agree entity-for-entity. Its module doc carries a correctness
argument and a measured crossover table.

**No render path called it until 2026-08-24**, and what happened when one did is below. Verified 2026-08-23: outside `visibility/`, every mention of
`RenderAabbTree` is the `pub use` in `lib.rs`, the doc example there, the benchmark, or its own
test — and that test *prints the fact* at line 1411. Both draw paths
(`batching.rs:424`, `gizmo-studio/src/render_pipeline/mod.rs:255`) call
`classify_visibility_world` linearly on every mesh with no index in front of it.

The framing that makes this "unwired" rather than "unfinished": `lib.rs` positions the tree as
game-facing API — *the renderer does not iterate entities, so the cull is yours* — but the engine
ships two paths that **do** iterate entities, and neither uses it.

Why this matters is measured in `occlusion_culling`. At 60 000 entities the frame costs 18.94 ms
with **every object culled** and 18.54 ms with every object drawn — culling saves nothing, because
the per-object walk that precedes the cull decision is the whole cost. Decomposed:

| | ms | attributable to |
|---|----|-----------------|
| 0 entities | 5.82 | baseline |
| 60 000, transforms only (no `MeshRenderer`) | 10.48 | **+4.66** transform systems |
| 60 000, all frustum-culled | 18.94 | **+8.46** batcher walk |
| 60 000, all drawn | 18.54 | **−0.40** the actual drawing — inside noise |

Drawing 60 000 cubes is unmeasurable next to deciding whether to draw them. The batcher's walk is
the single biggest term.

**Wired 2026-08-24 as an opt-in resource, and measuring it corrected the paragraph that used to be
here.** That paragraph read "an index in front of it is precisely what removes that walk for culled
objects". True of the camera frustum, false of what the batcher actually queries: the union of the
camera **and the four shadow cascades**, because an off-screen caster still has to reach the shadow
maps. Traced on the same 60 000-cube scene:

| scene | candidates | query |
|---|---|---|
| sun on, all cubes in view | 60 000 | 12.3 ms |
| sun on, all cubes behind the camera | **60 000** | 5.4 ms |
| sun off, all cubes behind the camera | **0** | **0.005 ms** |

With a shadow-casting sun the index culls nothing in either case — the cascades cover the scene, so
their union accepts everything the camera rejected — and then pays to write 60 000 keys into a
`Vec` and sort them. Frame time with the index wired in: **18.84 → 35.75 ms** (all visible) and
**19.73 → 27.23 ms** (all behind the camera). Without cascades the same scene culls completely and
goes **12.72 → 10.14 ms**, a 20 % win.

So `VisibilityIndex` exists as a resource the batcher uses when present, default absent, with the
three conditions written on it: static scene, high cull rate, and cascades that do not cover
everything. `the_spatial_index_renders_the_same_frame_as_the_linear_walk` guards correctness
pixel-for-pixel and goes red on a single dropped entity (227 pixels).

The module's own table puts the crossover for cull *time alone* between 8 k and 32 k meshes
(0.141 µs/entity of walk against 0.022 µs/entity of test at 32 k) — which is the number that made
this look unconditionally worth doing, and it measures the half of the problem the cascades do not
touch.

Its docs are honest about the limits: *"Measure on your own scene before believing any of the
above"*, and it is explicitly **not** an occlusion structure.

### F2. Irradiance volumes — wired 2026-08-24

This one contains a complete irradiance-volume implementation: `SHCoeffs` with
`add_directional_light` / `evaluate` / `lerp` / `to_gpu_data`, `LightProbe`, and `ProbeGrid` with
analytic baking and trilinear sampling. It has **seven tests**. It is `pub use`d from `lib.rs`.

And nothing uses it. Measured 2026-08-23:

| search | result |
|---|---|
| files mentioning `ProbeGrid` outside `gi.rs` | only the `pub use` in `lib.rs` |
| callers of `to_gpu_data` | **only its own test** |
| shaders reading SH coefficients | **none** |
| demos using it (before `irradiance_volumes`) | **none** |

Written, tested, exported, unplugged — until 2026-08-24. `irradiance_volumes` drove it by hand to
show the maths was sound: 48 probes baked from the scene lights, sampled per object, applied to
albedo on the CPU because the pipeline could not. The blend was correct: red-dominant
`(0.935 0.462 0.333)` on the left, blue-dominant `(0.366 0.533 0.902)` on the right.

**Now the pipeline can.** `IrradianceState` uploads the grid — probes as `SHCoeffs::to_gpu_data`'s
existing 28-float layout, so there is one definition of it rather than two — and `irradiance.wgsl`
is a direct port of `ProbeGrid::sample` + `SHCoeffs::evaluate`: same trilinear blend over the same
eight corners, same basis constants, same clamp. Bind group 3 of the deferred lighting pipeline,
which was free. Always bound, because wgpu requires a declared group to be: a renderer with no
baked GI binds one zeroed probe and the shader returns black.

Measured by running both paths over the same grid and the same scene, with only the application
route differing. The red-minus-blue difference across the seven spheres:

| sphere | CPU | GPU |
|---|---|---|
| −3 | +17.6 | +46.9 |
| +0 | −9.0 | −8.1 |
| +3 | −48.9 | −79.7 |

Both fall monotonically, **correlation 0.99887**, scale factor 1.92. The scale difference is not an
error: the CPU path folds irradiance into albedo (0.18 base + irradiance, then multiplied by direct
light) while the GPU path leaves the sphere white and adds the indirect term separately. The
*shape* of the blend — what the probes are for — is the same curve.

`a_baked_probe_grid_reaches_the_frame_with_the_right_colour` guards both halves: the grid changes
the frame (0 pixels when the shader's contribution is removed) and changes it in the direction the
coefficients say (red-baked raises red more than blue — which fails when `evaluate` is replaced by
its magnitude).

~~Still missing: a **component**.~~ **There is one since 2026-11-02** (`4d85ec92`; this line was not
told): an entity carries an `IrradianceVolume` — a box and a probe count — and the engine bakes it with
no grid built or uploaded by hand. **Since 2026-11-12 it bakes the scene, not the lights**: each probe
captures the lit scene six ways, the sky left out, and projects it into its harmonics on the GPU, so the
volume holds the light the scene bounces (`an_irradiance_volume_holds_the_light_the_scene_bounces`; the
§A table's row has the numbers). The analytic bake it replaces put each light's direct light in again,
unshadowed and 2.25 times too bright. ~~One volume a scene~~ — **several since
2026-12-30**: up to 16, the smaller over the larger, each fading over its `blend_distance` where two overlap and
keeping to its own side where two touch; one that comes or changes is baked alone. ~~A probe inside a
wall sees the wall's inside, with nothing marking it invalid~~ — **left out since 2026-12-30**: a bake draws each
face's depth a second time with back faces shown, and a probe that sees backs over a quarter of its view lights
nothing where another corner of its cell is open. ~~The forward-only path (web, phones) has none~~ — **it has
since 2026-12-30**: the probes and their metadata on group 0 (bindings 19–20), the lit shaders built with `IRRADIANCE`
while a scene has a volume, the bake drawn through that path once its pipelines are ready. The same tests pass on
both paths, and headless Chrome draws one through WebGPU. **Not measured:** a phone's cost per pixel.

### F3. The water material route — wired 2026-08-24

`water.wgsl` was written, `water_pipeline` compiled and was stored in both `renderer.scene` and
`Renderer`, and **no pass ever bound it**. `MaterialType::Water` appeared only in tests, benches and
routing tables; no game code produced it and no draw path selected it. Verified 2026-08-23 in
`transmission`.

The cause was one line of `routing.rs`: `MaterialType::Water` returned **exactly** `Pbr`'s answer —
instance flag `0.0`, `skips_deferred` false. So a water material was a PBR material that happened to
carry a different name, and the pipeline named after it compiled every run for nothing.

**What wiring it required.** `Routing::is_water`, and forward-only. Not for the reason the other
forward types are forward: water displaces its own vertices in the vertex stage, so a G-buffer
filled by a shader that does not would record the *flat plane's* depth and normals while the visible
surface is somewhere else — the difference between the passes is geometry, not shading. That also
takes it out of the z-prepass and both shadow passes, which is the same exemption `unlit` already
carries. `is_water` then joins `BatchKey`, because water and unlit both set `unlit` and an
untextured plane of each shares the cached white-texture bind group: without it the two batches
have an identical key and one of them draws with the other's pipeline.

| | measured |
|---|---|
| same surface, `with_water` vs `with_pbr` at the same albedo/roughness/metallic | **10 568 / 16 384** pixels differ |
| the same comparison with the `Water` arm of `route` put back | **0** — bit-identical frames |
| two seconds of elapsed time, water vs water | **3 730 / 16 384** pixels differ |
| the same comparison with the shader's old clock restored | **0** |

**Wiring it uncovered a second dead thing inside the first.** `water.wgsl` read elapsed time from
`scene.camera_pos.w` — a slot `frame_uniforms.rs` fills with a constant `1.0` and `gpu_types.rs`
documents as unused. Time lives in `cascade_params.z`. So even once bound, the ocean would have been
a *fixed* displaced surface, frozen at t = 1.0, which is entirely plausible in a still frame and
invisible to any single-frame test. Only comparing two times catches it, which is why
`the_water_surface_is_drawn_by_its_own_pipeline_and_moves` renders three frames rather than two.

**And a third thing the route needed and the engine did not have: geometry.** The displacement is
per vertex and `AssetManager::create_plane` is four vertices, so a Gerstner ocean built on it is a
quad with four moving corners. `create_plane_subdivided(size, segments)` is the missing primitive —
same winding, same normals, same world-unit UVs, checked against `plane_data` exactly at
`segments = 1`.

**Limits, written down rather than discovered later.** The water pipeline alpha-blends *and* writes
depth (a surface, not a pane), and it culls back faces — so `Material::with_double_sided` is
load-bearing here, unlike on the transparent pipeline which is `cull_mode: None` already; the
`water_double_sided_pipeline` variant exists for the swimmer looking up. Water casts no shadow,
which also took it out of `classify_visibility_world`'s caster predicate — an off-screen water
surface was being kept and uploaded for a shadow map nothing writes. It does not refract: the
Fresnel term adds a sky reflection and the alpha blends, but the scene behind it is not bent, so the
transmission gap in `demo/src/bin/transmission.rs` is untouched by this.

**The editor path was wired in the same change, and had to be.** `gizmo-studio` picks pipelines in
its own passes and had no water branch — the same shape as its missing custom-material branch — but
here silence was not neutral. Water's instance flag went from `0.0` to `1.0`, and `shader.wgsl`
reads `1.0` as *skip the lights and return the albedo*, so the editor's opaque pass would have
turned the ocean into a flat rectangle: strictly worse than the accidental PBR it had before. It now
has its own water pass, and skips water in the opaque, double-sided, transparent and shadow loops.

That test is worth one note, because the obvious version of it passes while broken. Brightness does
not separate the two states — with the water pass removed the frame's σ was **8.99** against
**11.62** wired, since post-processing and the editor grid put variation in both. Displacement is
the one thing only `water.wgsl` does, so the assertion is about *time*: the same editor scene two
seconds apart differs by **4 633/16 384** pixels wired and **0** without, and a water-free scene is
carried alongside as the control that shows the clock moves nothing by itself.

---

All three are now plugged in — the spatial index opt-in with its conditions, the probe grid into the
deferred lighting pass, and water into the forward pass. They were the largest ratio of existing
work to delivered capability in the engine: all finished, all tested, and none reachable.

---

## G. Defects found and fixed during the sweep

Eight, all with regression coverage or an explicit report:

| Defect | Fix |
|---|---|
| Orthographic cameras jittered TAA into the wrong matrix column — a static scene had 2.1 % of pixels moving | Fixed + unit tests + a golden render test |
| A cut-out material fell into the transparent bucket as its alpha dropped, contradicting `Material::alpha_cutoff`'s own contract | Fixed in `batching.rs` + tests |
| The forward shader ignored `alpha_cutoff` entirely | Fixed in `shader.wgsl` |
| The **editor** draw path ignored it too — no threshold on its instances, and its bucket chosen from `is_transparent` alone. Found by `render_parity`'s inventory on 2026-08-22 and left standing; measured 2026-08-24 at 11 654/16 384 pixels that should have been discarded | Threshold on the instance + `draws_blended` shared between the two loops, and a studio pixel test that is empty when it works |
| Spatial audio's ears were **mirrored**: `listener.right` was the negation of `Camera::get_right()`, so a sound on the camera's right reached the left ear in every simple-scene game | Fixed + a regression test that sweeps a full turn of yaw |
| `Renderer::exposure` is read by nothing; the game path reads `Camera::exposure`. A demo's exposure slider was wired to the dead field | Slider rewired; dead field documented |
| `vignette` was unreachable without the `PostProcess` component (D5) | `Renderer::vignette_intensity` added; no pixel changed |
| A `#[cfg(test)]` module placed mid-file truncated what `render_parity` could see, mis-reporting 14 capabilities as editor-only | Module moved to the end of the file |
| The fly camera wrote its pose to **every** camera in the world, so a second camera could not hold its own (D7) | Filtered to the camera `active_camera` names + a regression test that goes red on revert |
| `Gizmos::depth_test` selected between two pipelines built from **identical** state — both `CompareFunction::Always` — so the field's own doc ("whether the lines are occluded by the scene") was false. Found 2026-08-24 while building the text overlay pass, which is the same pipeline pattern | The depth-tested one is `LessEqual` now + a golden test that goes red on revert (a line behind a wall leaks 115 px with the old state, 0 with the new). **No picture the engine draws changes today**: `Gizmos` derives `Default` (false) and `gizmo-studio` writes `false` explicitly, so the broken half was never selected |

Reported and now documented rather than changed: `set_update` still replaces the simple scene's
hook (D8), but it warns when it overwrites one and its docs say so, and
`gizmo::simple::simple_scene_update` is public so the four jobs can be kept; `DespawnAfter` is
still inert without `LifetimePlugin` (D9), but its own docs now say so.

Reported, then closed 2026-11-07: deferred `alpha_cutoff` needed the z-prepass to gain a fragment stage, and it did, for a draw that discards;
`Material::emissive` is dead in the deferred path (D4). ~~the editor path never learnt
`alpha_cutoff`~~ — **closed 2026-08-24, see D1.** The two were one sentence and are not one
problem: the editor draws *forward*, where the threshold only had to reach the instance, while the
deferred route needed a fragment stage.
