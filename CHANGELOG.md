# Changelog

## crates.io — three names from the previous repository closed out (2026-08-23)

`gizmo-physics`, `gizmo-network` and `gizmo-studio` were published from the old self-hosted
repository and were left behind by the move here. All three still carried
`repository = git.bedirkaraabali.com/bdrtr/Yelbegen-engine` and — word for word — the same
description as the live crates, so `cargo add gizmo-physics` handed out a 0.1.2 from May 2026
with nothing to say it was the wrong line.

The cleanup after the move *was* done for the names that survived it: `gizmo-engine` and
`gizmo-core` both have their pre-move versions yanked. These three were simply missed, and the
repository kept no record of the old generation at all — "Yelbegen" appears nowhere in it, which
is why nobody noticed. `docs/AUDIT-2026-08.md` had caught half of it, flagging a README claim
about a `gizmo-physics` crate as wrong because no such crate is in the workspace; what it did not
check was whether the *name* was still live on crates.io.

Each got a final release that says where it went, and every earlier version was yanked:

| name | tombstone | points at |
|---|---|---|
| `gizmo-physics` | 0.1.3 | `gizmo-physics-core`, `-rigid`, `-dynamics`, `-soft` |
| `gizmo-network` | 0.1.8 | `gizmo-net` |
| `gizmo-studio` | 0.1.8 | nothing — the editor ships with the repository, `publish = false` |

The tombstones stay unyanked on purpose. A crate with every version yanked still shows up in
search but answers nothing; this way the page answers the question the searcher actually has.
Sources are in `deprecated/`, excluded from the workspace so they can never enter the engine's
dependency graph.

Verified end to end: `cargo add gizmo-physics` now resolves to 0.1.3, building against it emits
`use of deprecated crate gizmo_physics: DEPRECATED — split into …`, and pinning `=0.1.2` fails
with `version 0.1.2 is yanked`.

All notable changes to the Gizmo engine are documented here. The format is based
on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project aims
to follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

> **Versioning note.** `0.2.0` ships the whole workspace at one uniform `0.x`
> version on purpose: it bundles the large 1.0-readiness effort and the breaking
> graphics-stack upgrade, but **defers the hard `1.0` promise** to gain soak time
> on the new `wgpu`/`winit`/`egui` stack. The *staged* `1.0` model — promoting the
> dependency-light **Stage A** core (`gizmo-math`, `gizmo-core`, the
> `gizmo-physics-*` crates, `gizmo-scene`, `gizmo-net`, `gizmo-audio`, `gizmo-ai`)
> to `1.x` while the graphics/integration **Stage B** crates stay on `0.y` — is
> documented in [`docs/ENGINE.md`](docs/ENGINE.md) and remains the planned path for a
> later release.

## [Unreleased]

### Added

- Rooms with probes of their own, baked elsewhere: `IrradianceState::upload_rooms` takes a grid for each. They
  light nothing outside their box, and inside it stand in for the ambient.
- A texture read from a file as the GPU takes it, its whole mip chain: `<name>_<width>x<height>_<s>.bc7@<n>` in a
  `MaterialMaps`, from its `n`th level down (`.ham`: plain RGBA8). `AssetManager::forget_chains` and
  `forget_textures` let go of them, and of a picture's file, by name.
- A lightmap named `….srgb.png` is read as sRGB: 8 bits go further in a dim room.
- A model's meshes are made ready by half the cores, eight at most: a street's furniture, 146 meshes of over 20 000
  corners, was 23 s on one and is 8.
- `GpuFrames::overlapped` and `GpuFrames::renderer_mut`, for measuring.
- **A skinned model far off is drawn by fewer triangles** (`Mesh::coarser`, `CoarserLevel`): index lists of a half, a
  quarter… of its triangles over the same vertices, made by meshopt when it is loaded, and the coarsest that is nowhere
  off by more than half a pixel is drawn, into the picture and the shadow maps. A thousand fish of 2 159 triangles took
  the GPU 9.1 ms and take 2.9; three thousand 23.3 and 6.1. Not where the transform mirrors it, and not in a browser.
  Found drawing ten thousand.
- **A crowd's instances are worked out by every core**, and every scene's are put in order before they are moved rather
  than moved into each order: 22.5 → 18.5 ms for the 50 000 pieces of ten thousand fish, and the same picture to the bit.
- **A still model far off is drawn by fewer triangles too**, where it has more than `LOD_MIN_CORNERS` corners: the same
  lists, in place of the one second level past fifteen radii, and freed from the seams of its texture, which kept a
  scanned boulder from having any. A corner of scanned coral and rock, 150 000 triangles a coral, took the GPU 176 ms at
  1080p and takes 37. What the transform mirrors, skinned or not, is drawn by them as well, and
  `MeshRenderer::lod_bias` moves them. An orthographic view's are by how large a thing is in it. Not for a mesh in a
  `MeshArena`, which keeps its second level. `CoarserLevel` has a field more, `mirrored_index`.
- **`MaterialMaps::height`: a surface with a height map is seen with its relief** (parallax occlusion). White lies at the
  mesh, black `height_depth` metres under it, whatever the tiling or the instance's scale; pebbles stand in front of the
  hollows behind them and throw the sun's shadow into them, and the point seen moves as itself for TAA. Deferred and
  forward (a browser's and a phone's path), in a game's own surface through `standard_surface`, keyed, saved and in the inspector. The mesh's
  outline and the shadow it casts stay flat, and the relief fades where it is a pixel or so. In the reef corner, its sand
  and two of its rocks: 0.6 to 0.8 ms of a 1080p frame; a material without one pays nothing measurable. `Surface` has two
  more fields (`sun_shade`, `beyond`) and `SurfaceInput` `to_viewer` and `to_sun`; `MaterialParams` is 64 bytes, was 48.
- **A live `IrradianceVolume`: bounced light that follows the lights, and comes from what is off the screen too.**
  `with_live()` lights a volume's probes again every frame, where a bake held what the light was; `around_camera(size,
  probes)` makes one that goes with the camera. What each probe sees is drawn once and kept as surfaces, which the frame's
  sun, lights and sky then light, and each other. `captures_per_frame` small pictures a frame see what moves. The reef
  corner at 1080p, 256 probes: some 0.5 ms of the GPU and 1.6 of the CPU a frame. What is unlit or transparent sends it no
  light. Not on the forward-only path (a browser's and a phone's), where a live volume is baked and one that goes with the
  camera is left out. **Breaking:** `IrradianceVolume` has three more fields, and `IrradianceState::end_bake` takes the
  device. `gizmo_math` exports `IVec3`.
- **Textures held by the levels that are seen: `Renderer::set_texture_levels`.** Called before the textures are loaded, it
  keeps 256 texels a side of each on the GPU and brings the finer levels while something is near enough to show them; they
  wait in a file that is gone with the process, as large as the compressed textures are. In the reef corner 1,557 MB of
  textures are 184 to 538, for the same picture; the longest frame of a flight past it all was some 3 ms longer. Where
  the GPU's memory is filling, every texture gives up a level, and has it back once there is room. Off by default, and where textures are not
  compressed (a phone, a browser). `Renderer::texture_levels` says how much is held, and whether all that is seen has
  come. **Breaking:** `Mesh` has one more field, `uv_per_metre`.
- **A baked irradiance volume is drawn small**: 256 pixels a side a face, in place of the window's size, for the 32 its
  light is worked out from. The reef corner's 105 probes add 8 s to its start and added 12.
- **An exported game ships its lightmaps and its surfaces' own textures**: the exporter listed four of a material's maps and
  neither of these.
- **Water, what the wind sways and a game's own vertex stage are drawn by all their triangles** whatever `Mesh::coarser`
  says: their vertices move as they are drawn. A sea's flat grid had come down to a few triangles and its waves with it.
  A coarser list also keeps where the lightmap is read.
- **A coarser list keeps the colours a mesh's vertices hold**: they count as error like its normals and UVs. They did
  not, and a box of a colour a face, drawn by one, had its faces run into each other.
- **The sun's cascades draw a still model by as few triangles as their texels show**: of `Mesh::coarser`, the coarsest
  nowhere off by more than two of the cascade's texels, which is how far a lookup stands off the surface already. They
  drew it as finely as the picture did, the far cascades too. The reef corner's shadow maps took 11 to 17 ms and take 3.5
  to 5.6; at most one pixel in 1 800 differs by more than 24 of 255.
- **`ViewDistance`: how far everything is seen, as one setting.** Each thing's `DrawDistance` was its own and nothing
  scaled them together, so a game's "view distance" went over its entities. A resource now moves every edge, in every
  view; the settings screen has it as a slider (`Settings::view_distance`, 50 to 200 %).
- **`docs/OZELLIKLER.md`: what the engine has, by subject**, each feature with its name. A test holds the names to the
  engine's, and every component a scene can hold to the list.
- **Materials' textures are held compressed**, BC7 and, for normal maps, BC5: a quarter of the memory. They are made on
  the GPU when a texture is loaded, in no measurable time, on any device that reads them (every desktop's). Yem holds
  704 MB on the GPU instead of 1 413 and never more than 1 282 while loading instead of 2 042. Not compressed: under
  256 × 256 texels, sides that are not multiples of four, a glTF file that samples `NEAREST`, lightmaps, and what the
  game writes itself. **A shader of your own that samples `t_normal`** passes the texel through `unpack_normal`, from
  `gizmo::material`.
- **`gpu_memory::GpuMemory`: how much of the GPU's memory there is and is taken**, as Vulkan's driver says. Once half is
  taken, textures are loaded at half their size a side, and past three quarters at a quarter, rather than until an
  allocation fails. `GIZMO_GPU_MEMORY_MB` tries a game on a smaller budget.
- **`SsrState::steady`: reflections that hold still as the camera walks.** TAA finds a pixel's past by its surface's
  motion, and a lamp seen in a floor does not move with the floor, so a polished floor blinked. On, each reflection is
  blended into its own past, found by the reflected image's motion; each camera keeps its own. Off by default. A floor
  under small lamps flickers by 0.0021 where it did by 0.0081. Found walking the street of the ship Likya, as the next
  three.
- **`Renderer::bloom_glint_limit`**: the most one pixel brings to the bloom, so that a crystal's glint, there for one
  frame, is not a flash over a third of the picture. 0, the default, is no limit.
- **`TaaState::motion_share` and `motion_slack`**: how much of a frame a moving point takes, and how far its history may
  lie from what is round it. The defaults are what was fixed before.
- **`Underwater::with_absorption`: what the water takes, by channel.** It was the clear sea's whatever the water's colour,
  so a red sea's sand was turquoise and a red coral eight metres off was brown. `Underwater::SEA` is the default, and
  draws what was drawn. Found writing Yem.
- **`RenderLayers`: which cameras see an entity**, and everything below it — each player's own ghost, marker or
  first-person arms in a split screen. An entity without one is seen by every camera and a camera without one sees layer
  0, so only the exception is marked. To a camera that does not see it, it is hidden as `IsHidden` hides: not drawn, no
  shadow, no light, no sprite, no decal (on the forward-only path decals are every camera's). Saved with the scene.
- **`minimap_add_pane`: the minimap once for each player.** A `MinimapPane` shows the same painting through an image and a
  `MinimapView` of its own; `minimap_place_pane` moves it. There was one minimap a world. A turned view is written in
  0.40 ms where it took 0.64 (256 × 256, on a busy laptop core).
- **Bodies may be added and removed inside a rollback window.** `WorldSnapshot` holds which bodies there are, in which row,
  and their shapes, so a restore over a throw takes the thrown body away and one over a removal brings it back; it set the
  poses of one body set over the rows of another. Found writing Çatı.
- **`PhysicsWorld::refresh_queries`**: `overlap_shape`, `raycast` and the others answer for the bodies where they are now.
  After a `restore_snapshot` they looked in the boxes of the future rolled back, and a fist that had landed hit nothing: the
  restore calls it, and a `RollbackSession` before each tick's inputs and its rule. Queries go through their candidates by id,
  so what they return no longer depends on the tree's history.
- **One match, the same bits on Linux and on Windows.** `gizmo_math::portable` holds `sin`, `exp`, `atan2` and the rest from
  a library the engine carries, and the physics crates, `sea` and `Rng` use it: they asked the platform's C library, whose
  last bit differs. Four matches of Çatı, two minutes each: they had parted within twenty seconds, all 68 hashes agree
  now. A rule both peers run should use it too. Results move in the last bits from the previous version's.
- **A rollback match outlives a link that drops.** A peer sends each input until the other says it has it, and goes on
  sending while it waits. It sent its last nine and no more: 0.2 s without a link, or packets overtaking each other, and
  the two played different matches. One packet a tick in place of nine. The wire is `ROLLBACK_PROTOCOL` 2.
- **`RollbackSession::desync`**, `silence`, `peer_left` and `leave`: the peers compare states every half second and say when
  they simulate different matches (`hash_state_with` adds the game's own state); how long the peer has not been heard; and
  whether it left, or was started again.
- **A game goes on behind a covered window.** On Wayland a window that is not seen gets no image to draw into, and the
  loop waited for one: under vsync the game stood still until it was seen again (5.07 s of a 5 s cover, measured under
  a headless Weston; a frame a second without vsync), and a match over a network with it. A draw the display holds for
  0.1 s is no longer waited for: frames are played undrawn, sixty a second at most, and after a second
  `WindowVisibility` says hidden, which neither Wayland nor Windows did. Quitting such a window no longer hangs either.
  `RenderStage::undrawn` is a stage's part of such a frame. Not with `with_render_thread(false)` or a raw render hook,
  whose draw is the loop's own.
- **A rollback peer whose game was closed comes back to the match.** `RollbackSession::allow_rejoin` (both sides, before
  the first tick): the one who stayed keeps every input, sixteen bytes a tick, and sends them to a peer that was started
  again, which plays them from the start, a second of the match a call, and goes on from where the two were — the game's
  own state with it. `catching_up` and `peer_returning` say so meanwhile. `InvitedTransport::host_again` opens an invite
  anew for the one who invited, with the same room at the relay. A crash ended the match for both. Tests:
  `gizmo-net/tests/rollback_rejoin.rs`, `rollback_invite.rs`.
- **Rollback peers meet by an invite.** `rollback::InvitedTransport` (features `rollback` and `client-server`) is
  a `Transport` opened with `host` and `join`: the same `Invite` text, router and relay as `client_server::invite`,
  for a game with no server. It takes whichever way answers, tries the others when that one falls silent, encrypts
  with the invite's code and lets no third between the two. A rollback game had `UdpTransport` and an address to
  type, and so no way in from another home. Tests: `gizmo-net/tests/rollback_invite.rs`.
- **`Box<dyn Transport>` is a `Transport`**, and `Hosting` and `InvitedTransport` are `Send + Sync`: a game that learns
  from its menu what it plays over keeps one session type, in its `World`.
- **Closing a session does not wait for the router.** Dropping a `Hosting` whose router had yet to answer held the
  frame for up to seconds; the thread now closes by itself what it finds it has opened.
- **A peer that is not there yet no longer ends a poll on Windows.** `UdpTransport` took the system's "nobody listens
  there" about a packet it had sent for the end of what had arrived.
- **`rollback::Cues` and `CueListener`**: what a rule says happened (a hit, a crate broken), kept in the state that is rolled
  back, and a listener outside it that says which are new and which were taken back. A hit re-simulated eight times is
  heard once, one a correction moved by a tick is the same hit, and one that never happened is `withdrawn`.
- **`RollbackSession::corrections`** and `rolled_back`: how far the last advance's late input moved each body, and how many
  ticks it re-simulated, so that a view can start from where the body was seen and let the difference fade. In Çatı at
  133 ms with a packet in five lost, the opponent's longest step in one frame: 1.40 m as it comes, 0.31 m on screen.
- **`AnimationStateMachine::follow`**: a state, and the time into it, by the game's own clock. A trigger is a moment, and a
  punch that a correction took back went on being thrown.
- **Writing a loaded image's pixels costs a fraction of what it did**: its mips are made with tables in place of a power per
  channel, and four texels alike are copied. 256 × 256 of painted flat colour, 1.72 → 0.11 ms; of noise, 1.36 → 0.40.
- **`ParticleEmitter::glow`**: how much of its light a particle gives off itself where the system's particles are lit
  (`GpuParticleSystem::lit`), so that sparks are bright beside shaded smoke. `GpuParticle::glow` takes the place of its
  `_padding`: a game that fills the record itself renames the field, `0.0` as it was.
- **A split screen is heard from each player.** Every entity with an `AudioListener` has ears; only the first had. A
  sound is as loud as for the nearest one, its side and Doppler shift are blended by nearness so it passes from one
  player to the other without a jump, and each one's ears turn as the view nearest to it.
  `systems::audio::{listeners, ears_toward}`: all of them, and the ears to give `AudioManager::play_3d`. A game that
  carries several `AudioListener`s and meant the first alone takes the rest off.
- **A minimap that follows the player and turns with the camera**: `Minimap::view` shows a `MinimapView` (a centre, the
  metres across, which way is up, `round()` for a disc) of the canvas, clicks and the view outline included;
  `gizmo::rts::camera_heading` is the way the camera looks along the ground.
- **`Renderer::set_local_exposure`**: local exposure turned on or off by one call on every path, the browser's and a
  phone's among them, which had none. They build it the first time it is asked for. `false` under WebGL, which has no
  compute shaders.
- **Lines round what is drawn in a browser and on a phone** (`Renderer::outline`), as on the desktop: round the lit
  surfaces and what shows its nearest layer alone, none round what is unlit. A game that set an outline and saw none
  there sees it now.
- **Lightning in the clouds shows in a browser and on a phone** (`Clouds::flashing`), in the sky and on the water. Other
  surfaces do not mirror it there. It costs nothing but in the frames that flash.
- **A roof keeps the rain off in a browser and on a phone**, off the ground, the water and the falling drops alike, as
  on the desktop. **A wet game draws the scene once more a frame there**, seen from above: 1 to 2.7 ms with 400
  objects at 1080p on a laptop's RTX 3050 (not measured on a phone). One with no roofs turns it off,
  `ShadowSettings::with_forward_only_rain_map(false)`.
- **Depth of field, chromatic aberration, the camera's motion blur and the underwater fog in a browser and on a
  phone.** `PostProcess` asked for them there and got none. **A game that sets them for its desktop build now draws
  them there too**: at 1080p on a laptop's RTX 3050 a depth of field takes 0.5 to 1.4 ms and a motion blur too little
  to measure (not measured on a phone). Motion blur there is the camera's own; what moves in front of it stays sharp.
- **Auto exposure in a browser and on a phone**: `Renderer::set_auto_exposure` turns it on or off on every path, and
  builds it there the first time it is asked for; a game that does not ask pays nothing. It says `false` under WebGL,
  which has no compute shaders. On the desktop `Renderer::auto_exposure` is there from the start, as before.
- **Bloom and the lens flare in a browser and on a phone**, where a game asks for them: `Renderer::forward_only_bloom`,
  off by default. By the desktop's settings and shaders (`post_bloom.wgsl`). Off, the path holds no targets for them
  and draws no pass; on, a 1080p frame takes 0.4 to 1.1 ms more on a laptop's RTX 3050 (not measured on a phone).
- **Irradiance volumes in a browser and on a phone**: the forward-only path bakes and reads them as the desktop does,
  its lit pipelines built for them only while a scene has one. There a volume lights the scene some frames after it
  comes, when those pipelines are ready; in a browser, at once. `Renderer::irradiance` and `irradiance_mut` are the
  volumes of whichever path draws.
- **Rooms the sky does not light, in a browser and on a phone**: `Renderer::set_interiors` did nothing on the
  forward-only path. Its lit pipelines are built for rooms while there are any.
- **An irradiance volume a room**: up to 16 `IrradianceVolume`s light a scene, where the first found was the only one.
  The smaller stands over the larger, two that overlap pass into each other over `IrradianceVolume::blend_distance`,
  and one that comes, changes or goes leaves the others' bakes. `IrradianceState::begin_bake` takes the volumes, and
  `begin_volume` and `end_bake` stand beside it.
- **Hills and walls hide what is behind them** (`gizmo_rts`): `SightGrid::update_over` takes a `SightRelief`, how high
  each cell stands, and leaves dark what a source has no line of sight to. `SightSource::eye` is how high it looks
  from. `SightGrid::update` sees by the radius alone, as before.
- **A smooth edge for the fog of war** (`FogOfWar::smooth`, off by default): a slanting edge of sight is a soft line
  where it showed the steps of the grid's cells. Four texture reads a pixel in place of one.
- **In a browser a model's large images are decoded by the browser**, on its own threads (WebCodecs'
  `ImageDecoder`), while the game runs on, and are sent to the GPU a few rows at a time. A model with two 4096²
  images and two smaller ones held a frame 188 ms as it was preloaded, now 28 (Chrome). PNGs are the same to the
  byte. Where there is no `ImageDecoder`, or the page is not served securely, the engine decodes them as before.
- **A ground dug in play no longer hitches**: `gizmo::terrain::ground_mesh_changing` makes its mesh with one vertex
  a sample and uploads it as given, and `ground_mesh` is the same for a ground that stays. 160 m at a sample a
  metre, made and uploaded: 2.3 ms, from about 29. `ground_vertices` is still the triangle list. Whether a mesh
  closes (`triangles_close`), asked of every one that stays, is found in half the time.
- **An asset pack is no longer held in memory**: what it holds is listed when it is mounted, and a file's bytes are
  read when they are asked for. `vfs::mount_pack_file` and `mount_pack_part` leave a pack on disk,
  `vfs::mount_pack_source` anywhere a `PackSource` reads; `android::mount_pack` reads from the APK and
  `web::mount_pack_from` from the browser's one copy. An 80 MB pack had added 154 MB to a game's memory in Chrome
  and adds none. `vfs::mount_pack` still copies the bytes it is given.
- **`ai`, `rts` and `terrain` are features of `gizmo-engine`**, on by default and in `headless`. **Breaking for
  `default-features = false`**: `gizmo::ai`, `gizmo::rts`, `gizmo::terrain` and `pointer::{cursor_on_heights,
  ray_on_heights}` were always there and now have to be asked for by name; `scene` and `scripting` bring `ai`,
  `rts` brings `terrain`. `gizmo-ai` had brought the rigid-body solver into every build, one that only draws too.
- **A game without physics has a window**: `with_simple_scene`, `simple_scene_update`, `HeadlessFrames` and
  `GpuFrames` need `render` alone, and with them `gizmo::pointer`, `gizmo::spawner`, `TransformPlugin`, 3D sound
  (without Doppler, which reads `Velocity`), texture streaming, a `Terrain`'s mesh and `gizmo::rts`'s drawing half.
  They were behind `physics`, most of them for `Transform`, which is not the simulation's. What makes a body still
  needs it: `SceneBuilder`'s shapes, `spawn_rigid_*`, `FixedPhysics`. With `physics` on nothing changes.
- **`gizmo-transform`**: `Transform`, `GlobalTransform` and `TransformData` in a crate of their own, over
  `gizmo-math`, with the ECS optional. `gizmo-physics-core` re-exports them at every path they had.
  `gizmo-animation` depends on it instead of on `gizmo-physics-core`, and so builds no collision detection.
- **A night's sky**: `Sky::with_stars` — stars as many and as bright as the real sky's, twinkling low, and the
  Milky Way — and `Sky::with_moon`, the scene's sun drawn as a `Moon` with its phase and its seas. Behind the
  clouds, on both draw paths; the stars come out as the sun goes down. (A game's night had a small white sun.)
- **`PlanarReflection::with_resolution`**: a mirror's capture drawn at a share of the frame's width and height, in
  screen targets of that size. At a half a sea reflects the same picture to the eye; Karayel's frame is 0.2–0.3 ms
  shorter on an RTX 3050 Laptop at sunset, and no shorter in its cargo ship. The capture's hand-over is timed in two
  laps, `render.mirrors.finish` and `render.mirrors.submit`.
- **Thin foam costs less.** Where a breaking crest's, a surf's or a wake's foam is so thin that its streaks alone
  leave none of it, its lace is not worked out: 0.19 ms of a 1080p sea on an RTX 3050 Laptop, the same picture.
- **Water takes the sun's shadow on the forward-only path** (a phone's, a browser's), one tap of its one cascade: a
  ship's hull and an island shade the sea there as they do on the desktop. Its water was the one lit surface built
  without `SUN_SHADOWS`.
- **`GpuFrames` waits for the forward-only path's pipelines.** That path builds what a frame first asks for (the
  sun's shadow, the rain) on a thread while a window draws on without it; a picture taken without a window after a
  few frames showed a scene with no shadows.
- **A shadow pass draws a heavy mesh's instances one by one.** They were culled in fours at the least, so that a
  cascade holding one tree of an island drew four. Of a mesh of 8192 triangles and more a chunk is one instance now:
  `karayel`'s shadow maps 0.91 ms to 0.74 (1920 x 1080, RTX 3050), and the maps are the same.
- **Falling rain rings a sea or a lake, and stops at a roof over dry ground.** `Rainfall::ripples` rang puddles
  only: a storm at sea fell on water that took no notice. The water shader now has the same rings, riding with the
  waves, as roughness where a pixel is wider than they are, and none under a roof. For that the rain map is drawn
  whenever it rains, no longer only when `Renderer::wetness` is set; without it rain fell through what covers it,
  a glass roof included.
- **`DrawDistance` can dissolve instead of switching: `with_crossfade(metres)`.** A model and its stand-in changed
  places in one frame, an island's trees all at once. Over a band about the edge the two are now drawn together,
  each with its share of the pixels, by the pattern a `LodGroup`'s levels split them by; shadows are split the same
  way, and the lamps below each light by its share. Every view of a frame has the camera's shares
  (`DrawDistanceFade`), a mirror of less detail its own. What draws no pattern (water, a game's own pipeline, a
  `MeshInstances` set) changes places in the band's middle. `DrawDistance` has a field more, 0 in a scene saved
  before.
- **An unlit object with `ShadowCasting::Only` casts its shadow.** An unlit material casts none, and that came before
  what the object asked for: one there for its shadow alone was neither drawn nor cast. It now casts what a lit one
  in its place would. One that is drawn casts none, as before.
- **A glTF file's meshes are uploaded once and share their buffers.** Every node had buffers of its own, also where
  many nodes name one mesh: a level of 664 nodes over 60 meshes was 664 uploads and as many binds and draws in a
  pass that saw it all. A mesh is now uploaded once, whichever nodes draw it (each keeps its own `Mesh::source`),
  and all of a file's lie in one vertex buffer and one or two index buffers made to their size, so what shares a
  material is bound once. A primitive whose material blends keeps buffers of its own for each node, so that it is
  still put in order by distance by itself; and blended draws of different meshes in one buffer, a `MeshArena`'s
  too, are no longer one batch. On that level: recording and finishing a frame 2.7 → 2.2 ms, its meshes' memory
  39 → 17 MB; the pictures of three levels differ by one step in at most 106 pixels, where two surfaces lie at one depth.
  `AssetManager::garbage_collect` lets a file's meshes go when none of them is drawn.
- **A pass of fewer than 1 024 draws is drawn one by one, not as indirect multi-draws.** wgpu checks an indirect
  draw's arguments in a compute pass of its own: with 300 draws a pass over shared buffers that took 0.1 ms more
  of the CPU and as much of the GPU than it saved.
- **`GpuFrames` times `frame.finish` and `frame.submit`**, as the window does: what wgpu does with the commands after
  the engine recorded them.
- **A shadow map draws its casters from the light outward.** Found by `dipkent`, 1920 x 1080 on an RTX 3050:
  the sun's cascades and the lamp's layer took 1.4 ms, and the nearest cascade, a ninth of the farthest's
  triangles, took longer than it: the cost was texels drawn over and over, in the order of materials. Nearest
  first, in 32 steps of depth so that what shares its buffers is still one draw, 1.1 ms (1.2 to 0.85 in its
  roofed level), and the maps are the same (`shadow_culling::{visible_runs, depth_from, nearest_first}`).
- **Ambient occlusion costs a quarter less, and auto exposure less than half, for the same picture.** Found
  by `dipkent`, 1920 x 1080 on an RTX 3050: 1.13 ms to 0.83 (1.51 to 1.10 where geometry fills the frame), and
  0.31 to 0.13. The occlusion's blur and upsample read each neighbour's point from the G-buffer, a texture four
  times the size, beside its occlusion; the point now stands in the occlusion's own texture, whose red, green
  and blue only repeated it (`SsaoState::ao_texture`: the occlusion is in alpha). And the frame's luminance is
  summed by 1024 workgroups where 256 left most of the card waiting. No pixel changed in four scenes.
- **The volumetric haze costs a quarter of what it did under water.** Found by `dipkent`, 1920 x 1080 on
  an RTX 3050: 1.85 ms to 0.50. Two thirds of it was sixteen looks a ray into the sun's shadow map for a haze
  the water's own shafts already stand for: a camera under a water with an inside now loses the air's sun over
  its first three metres (`Renderer::sun_in_air`, `VolumetricState::set_sun_share`,
  `the_sun_s_haze_stays_over_the_water`). And a frame of sixteen lights or fewer, above water or under it, asks
  each once a ray instead of walking the clusters for them; the air is the same
  (`a_few_lights_light_the_air_as_they_do_among_many`). A light whose position is not finite is left out of the
  frame's lights.
- **The water before a camera inside it costs a quarter less.** Found by `dipkent`, 1920 x 1080 on an
  RTX 3050: 3.1 ms to 2.25. Turned off part by part, two thirds of it was not the water's own pass. The
  copies of the frame water reads no longer build the blurred levels only rough glass reads (0.15 ms each,
  one a frame seen from over the sea, two from under it). The sun's shafts are marched at half the frame's
  size each way, 128 points between every sixteen texels, and laid together evenly: less grain in open
  water than the full-size march had (`the_shafts_under_water_show_no_weave`). The surface seen from below
  no longer works out the sky it does not reflect. `gpu.underwater` is the water's pass alone;
  `gpu.water`, `gpu.air` and `gpu.behind` are what it held besides.
- **A model can be built a part a frame, and a subtree is despawned as one.** Found by `dipkent`: the
  frame its next level was built in took 38 to 47 ms, the 1500 entities of a `GltfModel` made, copied for
  the draw and the old level's 1400 taken away. `BuildOverFrames` (`gizmo::renderer::gltf_model`) beside
  a `GltfModel` builds it at least that many entities at a time, hidden until it is whole;
  `GltfModelResolved` says when. `despawn_recursive` no longer unhooks every node from a parent that is
  going too (each was moved to another archetype and searched for among its siblings), and does not
  recurse: a chain of 200 000 is taken away without a stack to overflow. The draw's copy despawns the
  same way. A despawn hook now finds the entity's `Parent` still on it. That frame: 21 to 25 ms, of
  which the game and its preparation 7 to 10 (it was 21).
- **A shadow map draws a mesh by one vertex a place**: a hard edge or a texture's seam is several vertices in one
  place, and a shadow map shaded each. A mesh now keeps a second index list for them
  (`Mesh::shadow_first_index`): the same triangles, by vertices that differ in where they are or which joints
  they follow. Of three lamps over 240 people: 4.1 ms of the GPU's frame, now 2.4, and the same picture to the byte.
- **A route that does not exist is searched for once**: a search that runs out of cells leaves its `NavGrid` where
  its start can get to, and until the grid changes a route out of there is refused without looking. 240 agents
  after a target walking about a closed room: 3.5 ms a frame, now 0.4. And the log is told of failed routes at
  most every ten seconds, with how many, and one agent's place and target.
- **The render world's copy takes what the draw reads**: `Extractor::component_as` copies a component through a
  function, and a `Skeleton` goes as `Skeleton::drawn`, its poses empty — a custom pass that read them from the
  copy reads the game's instead. A value the copy already has is written in place. With a hierarchy's levels
  placed on all cores, preparing a frame of 240 people went from 6.0 ms to 2.4. The profile names the parts:
  `render.copy`, `render.transforms`, `render.interpolate`.
- **A crowd's shadows are culled by the few, not by 64**: a shadow pass takes or leaves a batch's instances in
  chunks, and a chunk is now sized by its mesh's triangles, 4 to 64 (`shadow_culling::chunk_size`,
  `spatial_order_for`, `chunk_by`). 240 people under three shadowed lamps: 18 passes drew 19 981 instances in
  7.8 ms, and now draw 11 479 in 3.8.
- **A scene keeps a model's `DrawDistance`**: it was not registered, so a reopened scene drew both of a pair.
- **One of a crowd can step out of it and back**: `PosedLive` on a crowd model's root poses it live — layers,
  reaching hands, a state machine — and taken off puts it back among the baked. Nobody sees either: a frame
  differs by a ninth of what the stillest frame of a walk changes. 240 knights cost 0.37 ms of posing, 0.67
  with 12 of them live, 5.8 with all.
- **What a crowd's character carries stays on it**: a helmet or a cape attached to a bone hung where the bind
  pose had it, by the hip. The bone is now where the baked pose has it.
- **A crowd's baked poses are given back** with their file (`ModelPreloads::release`); they were kept for good.
- **A client can send what must not be lost**: `NetworkClient::send_reliable`, on a channel of its own. The one
  it had drops what the network drops, so a door closed or a dose given could go missing. A hundred sent over
  a link losing one datagram in five arrive, once each and in order.
- **A crowd over the network is a third of the size, and does not freeze**: `client_server::crowd`. A
  `WorldStateUpdate` is one message, lost whole with any of its datagrams; 240 guests at 100 ms and 5 % loss
  all stood still in 48 frames of 1079. `crowd_updates` sends ten bytes each in datagrams that stand alone and
  `CrowdView` draws them: none of those frames, and nobody more than 0.87 m from where the server has them.
- **An input says where the player looks** (`PlayerInput::look`, `ClientPredictor::add`), so a blow is judged by
  the look of its own tick. **Breaking:** `PlayerInput` has a field more (it is `Default` now), and
  `PROTOCOL_ID` is 9.
- **A game can save without holding up a frame**: `SaveData::save_in_background`. A save waits for the disk,
  6 ms of a 16 ms frame on a fast one; now a thread writes it, as atomically, the newest of a burst.
  Dropping the `SaveData` (or `flush`) waits for the last write, and `take_failure` tells one that failed.
  Found writing `dipkent`.
- **Water can have a roof over it**: `Underwater::under_roof`. In the open sea what stands in a shadow still
  glows with the light of the water around it, and the sun is asked for where it comes through the surface;
  so a flooded cistern shone right through its vault. Under a roof the sky's light is gone and the shafts
  come only where the sun's shadow map says the sun gets in. Found writing `dipkent`.
- **Soft-shadowed texts far apart are blurred apart.** Every screen text of a layer with the same shadow blur
  went in one box, so a title at the top of the screen and a hint at its foot had all the screen between
  them blurred, 361 reads a pixel: 1.6 ms of a 1920 × 1080 frame for two short lines, now 0.35. Glyphs
  whose shadows could touch still share a box, so the picture is the same. Found writing `dipkent`.
- **The shafts of light under water cost a fifth of what they did.** Each of a shaft's points asks the sun's
  shadow map whether something floats over it, strewn up to metres about to soften the shade, and strewn so
  neighbouring pixels read the finest map all over: 4.5 ms of a 1920 × 1080 frame. They now read the
  coarsest map whose texels are no wider than the point is strewn, and `gpu.underwater` goes from 7.2 ms to
  3.1. Under a hull the picture differs by 0.02 % on average. Found writing `dipkent`.
- **Models made ready while the game runs on, and given back.** `ModelPreloads`, a resource: `request(path)`
  imports a glTF file on another thread, its upload with it, `is_ready(path)` says when a `GltfModel` of it
  costs nothing to place, and `release(path)` forgets it. A `GltfModel` was imported inside the frame that
  first asked for it: a level of 14 MB held that frame 871 ms, one of 56 MB 1069 ms, one of 77 MB 922 ms;
  asked for ahead, the longest frame is 50, 33 and 25 ms, of which 42, 31 and 25 are drawing the model. And
  no imported file ever left: 256 MB of the second stay on the GPU no longer. A `GltfModel` of a file still
  on its way waits for it. A browser has no thread for it: there the import takes 4 ms of each frame, an image
  or a mesh at a time (`ModelPreloads::over_frames` sets how much, and does the same on a desktop). Until
  2026-12-29 it was all in the next frame, and a level of 18 MB held that one 336 ms in Chrome; the longest
  is now 26, of 40.
  Found writing `dipkent`. On a GPU: `cargo test -p gizmo-engine --test preload -- --ignored`.
- **Water is seen from inside.** `Water::with_inside(Underwater::new(colour, visibility))`: a camera under
  the surface looks through water. Light goes with distance, the red first, into the water's own colour,
  which darkens with depth; the surface from below is Snell's window with the sky in it and a mirror round
  that; the waves throw a net of light on what faces up, and the sun comes down in shafts that what floats
  cuts (`with_sunlight` sets both). The waterline is found pixel by pixel, so a camera half under shows
  both. A water with no inside draws as it did, and one with an inside costs nothing from over it but its
  surface's back faces. Desktop path only; what blends — particles — is drawn after it and not dimmed, and
  a lamp's light on the bottom is dimmed by depth as the sun's is. 5.0 ms
  of GPU at 1080p with twelve steps along the shafts (`karayel`'s reef); it takes eight.
  Found writing `karayel`. On a GPU: `cargo test -p gizmo-engine --test ocean -- --ignored inside`.
- **Surf can keep to the land.** `Water::with_surf_in_lees` looks for a shore only about the sea's lees:
  what tells one is a face turned up under the water, and a ship's bilge or a whale's back wore a white
  stripe for it.
- **A texture the game draws while it runs, to be looked at.** `TextureWrite::picture` (and
  `Renderer::write_picture_texture`) is `TextureWrite::new` with the pixels read as sRGB colours and the mip
  chain made again at every write: an instrument's screen or a television neither shimmers from across the
  room nor smears at a grazing angle.
- **Rooms the sky does not light** (`Renderer::set_interiors`, `gizmo_renderer::interior::Interior`): the
  lighting pass gave every surface the sky's light, whatever stood in between, so a cabin with its
  door shut was as bright as the deck outside. Inside an interior, a box with a pose (it turns with a
  ship), the room's own ambient stands in for the sky, in the diffuse light and in reflections; lamps,
  and the sun through a window, light it as before. Up to four a frame. The deferred path's and the
  transparent surfaces drawn over it; the forward-only path lights a room as it did. On a GPU:
  `the_sky_does_not_light_a_room`, `a_room_turns_with_what_carries_it`.
- **Rain, spray and smoke through glass** (`Renderer::air_behind_glass`, off by default): glass writes
  depth, so what flew behind a pane was hidden by it. On, the GPU particles and the rain are drawn a
  second time into the frame the glass looks through. For a camera behind its glass, a wheelhouse or a
  car: what flies in front of a pane would show through it as well. On a GPU:
  `rain_behind_glass_shows_when_asked`.
- **A sea is seen through glass.** Blended water was drawn after the glass, which had written depth, so
  through a window there was no sea. It has a layer of its own now, ahead of the glass, and the frame
  is copied again with the water in it when both are in view. Found writing Karayel. On a GPU:
  `a_sea_is_seen_through_glass`.
- **Lightning in the clouds** (`Clouds::flashing(heading, strength)`): the clouds lit from inside for a
  frame, brightest toward the stroke, in the sky and in what mirrors it, without drawing them again. A
  game hands the sky a flash that flickers and dies; the light it throws on the scene is the game's own
  `DirectionalLight`. Desktop only: the forward-only path's flat clouds do not flash. Found writing
  Karayel. Tests: `only_clouds_flash`; on a GPU `lightning_lights_the_clouds_it_is_in`.
- **A sea's short waves are a wind sea's, by a Fourier transform** (`gizmo_renderer::chop`). Under a
  `Sea`'s own waves the water drew eight trains of sines, which seen low over the water crossed in a
  weave. On the desktop, once a game has called `Renderer::set_water`, the waves from about nine metres
  down to six centimetres are now thousands, summed every frame into three tiles of 256 × 256 whose
  sizes share no simple ratio. They lean the surface and do not move it, so what floats is unchanged;
  their mips keep the slopes' variance, which roughens what a pixel cannot show. They run down the wind
  the sea's steepest waves run down. 0.13 ms of GPU a frame, and the water itself 0.5 ms cheaper at
  1080p in Karayel. They are the water pipelines' own group 5: group 0 is every pipeline's, and the lit
  shaders have no texture to spare. The forward-only path keeps the eight trains. Tests:
  `a_swell_does_not_turn_the_wind`; on a GPU
  `the_short_waves_are_as_steep_as_a_wind_sea_s_and_run_down_the_wind`.
- **Clouds with height to them, that shade the world** (`gizmo_renderer::clouds`; `Clouds::with_shadow`,
  0.75 by default). `Sky::with_clouds` drew one flat layer, worked out at every pixel of the sky and
  again in the water. On the desktop the same call now gives heaps of cumulus, marched through with
  light scattered in them: lit tops, dark undersides, bright rims before the sun. They are drawn into a
  cube — a 128th of it a frame, all from one moment, then faded in over the last — which the sky, the
  water, reflections and glossy surfaces read, and its unseen downward face holds their shadow, which
  surfaces, the water and the lit air multiply their sun by. 0.5 ms of GPU a frame at any resolution,
  about 100 MB while a sky has clouds; the first frame, or a sky that jumps, draws all of it at once.
  The scene block grew by 32 bytes. The forward-only path keeps the flat layer. Tests:
  `the_cubes_take_turns`, `a_sky_is_drawn_whole_only_when_it_jumps`; on a GPU
  `clouds_shade_the_ground`, `clouds_have_no_cuts`.
- **`PlanarReflection::detail` — a mirror may keep less of the scene's detail** (`with_detail`, 1 by
  default: all of it). A capture drew every leaf the frame did, and a reflection broken up by waves
  shows none of them. A mirror of less detail asks each `DrawDistance` as if everything stood
  `1 / detail` times as far off, so the plain stand-ins come in and the undergrowth goes that much
  sooner in it than in the frame; the lights stay the frame's. `DrawDistance` is now in the copy of
  the world the draw reads. Karayel's cliffs at 0.4: the capture's geometry 2.2 → 1.3 ms of GPU.
  Tests: `a_view_of_less_detail_has_the_stand_in_sooner`,
  `a_mirror_keeps_the_scene_s_detail_until_it_is_asked_for_less`; on a GPU
  `a_mirror_of_less_detail_reflects_the_stand_in`.
- **`Water::whitecaps` — the sea's sharpest crests break** (`with_whitecaps`, off by default). The
  foam a sea put on itself was a fleck on the chop, cut out by a hard threshold: Karayel's open
  sea had white spoons on it and no breaking wave. Now the crests that stand out of the sea by
  so many times its own spread whiten, torn along their length, and the foam stays on the water
  they leave, thinning into lace over some four seconds (the crest is looked for where it was 0.9,
  2.0 and 3.4 s ago; `crest_turns` works the turning out once a wave, on the CPU). A sea too flat
  to break has none, nor has a lee. Costs Karayel's open sea 0.5 ms of GPU at 1080p, and nothing
  measurable where little sea is in view. Tests: `crest_turns_look_back_along_the_waves`; on a GPU
  `a_steep_sea_s_crests_break`.
- **`Lee::with_weather_side` — an island shelters the water behind it, not the water before it.**
  A `Lee` was round: the cliffs an island turned to the wind stood in water as still as the cove
  behind it. Given where the wind blows to and what is left of the sea upwind, the share passes
  from one side to the other round the flanks. A lee without one is as it was. `Lee` has two new
  public fields, and `Sea::packed_lees` four more rows. Test:
  `a_lee_with_a_weather_side_leaves_the_sea_on_it`.
- **`ShipWaves` — the waves a hull under way makes** (`Renderer::set_ship_waves`). The water had
  a ship's white water (`WakePoint`) and none of her waves: in Karayel the sea ran through a hull
  making six metres a second as if she were not there. Now, for up to four ships: the wave the
  bow piles up and throws off to either side, the same from the stern, and behind them the
  pattern that stands in a wake — crests swept back along the two arms of a wedge 19.5° either
  side of the track, crests across the track between them a ship's speed apart (`2π·v²/g`), as
  high as the square of her speed (half a metre at 6 m/s), dying away astern. They are waves: the
  grid's vertices rise and fall with them, the surface is lit by their slopes, and the bow's
  wave breaks white at speed.
  The pattern lies along a **track** — where the bow has been, which the game keeps — so the
  wake of a ship that has turned bends as she did and does not swing round with her.
  `ShipWaves::height` is the same reckoning on the CPU: what is put there is at the drawn
  surface. Costs Karayel's water pass 0.25 ms of 2.85 (the slope is taken from the height under
  neighbouring pixels: worked out by itself it was seven reckonings a pixel and 0.5 ms).
  Tests: `a_hull_s_waves_lie_astern_inside_their_wedge`,
  `a_hull_s_waves_follow_the_way_she_came`,
  `ships_waves_are_packed_with_the_circles_that_hold_them`; on a GPU
  (`crates/gizmo/tests/ocean.rs`) `a_ship_s_waves_are_drawn_where_they_are_reckoned` — sixty-four
  markers 3 cm over and under `ShipWaves::height`, on waves from −0.2 to 0.4 m along a bent
  track, sort as the reckoning says; on water with no ship they do not.
- **`DrawDistance` — a whole model's level of detail.** `LodGroup` chooses between meshes of one
  entity; a model of many (a glTF island: its ground, its trees, its harbour, its lamps) had
  nothing, and Karayel chose by hand which island got the detailed model and which the plain
  stand-in — so the far islands were never more than stand-ins, however near the ship came.
  `DrawDistance::within(m)` on the detailed model and `DrawDistance::beyond(m)` on the stand-in,
  in the same place, and one of the two is drawn (`between(near, far)` for a middle level). Out
  of its range an entity is hidden with all below it, through the same door as `IsHidden`: not
  drawn, casting nothing, its lights dark — so each model carries its own lamps. The frame's
  preparation keeps it (`OutOfDrawDistance`, by the distance from the frame's camera to the
  entity's origin), with a band of three hundredths either side of an edge in which an entity
  stays as it was: a camera idling on the edge flicks nothing.
  Tests: `a_model_and_its_stand_in_change_places_at_the_edge`; on a GPU, through the game's own
  frame — which draws from a copy of the world, where the mark first did not arrive
  (`the_copy_holds_every_type_the_draw_reads` caught it) —
  `crates/gizmo/tests/draw_distance.rs`'s `a_model_and_its_stand_in_are_drawn_one_at_a_time`.
- **`PlanarReflection::without_shadows()` — a mirror's capture that draws no shadow pass.** A
  mirror's view planned the sun's four maps and the lights' as the frame's own does: the scene's
  shadow casters drawn again for a picture seen rippled in water. In Karayel (2026-12-25) that
  was 0.7 ms of GPU and a third of the capture's CPU time, for nothing the sea showed. A capture
  so marked is lit as a `CameraDetail::Simple` view is, with nothing in the light's way — under
  waves that is not seen; on still water a shadow cast across a beach is missing from the beach's
  reflection, which is why it is asked for and not the default. Saved with the mirror
  (`#[serde(default)]`: an older scene loads drawing them).
  The capture's own hand-over of its commands is now timed apart (`render.mirrors.submit` in
  `Renderer::draw_laps`): in Karayel it is half of `render.mirrors` (0.35 ms of 0.69), and is what
  remains of a capture's CPU cost — a view's uploads are written to buffers the next view writes
  again, so a capture cannot yet ride in the frame's own submission.
  Tests: `a_mirror_s_capture_has_its_shadows_until_it_is_asked_to_leave_them`; on a GPU
  (`crates/gizmo/tests/planar.rs`) `a_shadowless_capture_reflects_a_shaded_wall_as_lit` — a wall
  in a slab's shadow is as dark in the whole glass as seen directly, and sunlit in the shadowless
  one, while the wall itself stays in its shadow.
- **A mirror can ask for a plain capture.** A `PlanarReflection` draws the scene again, whole —
  the passes over the finished picture included: ambient occlusion and the volumetric light, a
  full-screen pass each. On Karayel's open sea, where the mirror is the water and its waves break
  the reflection up, those two were 1.8 ms of a 19 ms frame at 1920×1080, spent on a picture in
  which they cannot be told (measured with the frame's own GPU timer: the volumetric march 1.5 ms
  and ambient occlusion 0.3 ms in the mirror's view; the frame went from 19.1 to 16.9 ms, and the
  pictures are the same to the eye). `PlanarReflection::plain()` leaves the two out of that
  mirror's capture — put aside for its view, as the frame's history already is for every mirror.
  The default is the whole draw, as a looking-glass wants; a mirror saved before this loads whole.
  Tests: `a_mirror_is_whole_until_it_is_asked_to_be_plain`; on a GPU,
  `a_plain_capture_reflects_the_scene_without_the_air_s_light` (`crates/gizmo/tests/planar.rs`).
- **A sea has a shore: lees where its waves die down, and surf over a bottom that comes up.**
  A sea was the same sea everywhere. The swell that ran in the open ran as high up a beach and
  into a bay, and all a shore had was the hand's width of foam that anything standing in water
  has — Karayel's first island stood in a full sea, its beach flooded with every wave and its
  waterline a thin white scribble (2026-12-24).
  - `Sea::with_lee(Lee::new(centre, radius).with_edge(metres).with_swell(share))` — up to
    `MAX_LEES` (4) round stretches of sheltered water: within the radius less the edge the waves
    stand at `swell` of their height, and across the edge they grow back to all of it. A lee is
    part of the `Sea`, so `height`, `displacement`, `normal` and `velocity` are the calmer
    water's and what floats there rides the water that is drawn (`afloat_on_sea_system` with it);
    the water's shader reads the lees with the waves (`Sea::packed_lees`, five rows more of the
    water block), scales the waves, their slopes and their sway by `sea_shelter`, and lays the
    breeze's chop and whitecaps lighter there. A sea saved before lees loads with none.
  - `Water::with_surf(depth)` — over a bottom nearer the surface than `depth` metres the water
    whitens: whole at its edge, thinning into lace outward (the wake's lace), in bands that wash
    in, and more along one stretch of a shore than the next. The bottom's depth is the eye's line
    through the water stood upright, so it needs no map of the bottom; a blended surface's only,
    as what is under the water is. `0` (the default) is the shore as it was.
  Tests: `a_lee_calms_the_sea_and_what_floats_rides_it`, `surf_and_lees_reach_the_shader`; on a
  GPU (`crates/gizmo/tests/ocean.rs`), `a_lee_s_calmer_water_is_drawn_where_it_is_reckoned` (the
  markers of `what_is_put_at_the_sea_s_height…`, in a lee and across its edge) and
  `surf_whitens_the_water_over_a_shoaling_bottom`. A lee is round and is laid by the game: the
  sea knows no bottom, and a wave neither bends round a headland nor breaks on a windward shore.
- **A sky has clouds.** `Sky::atmosphere` was a clean dome: half of every outdoor frame a
  gradient, with nothing for a low sun to light and nothing for water to reflect but that
  gradient — the first thing missing from Karayel's picture once its sea was right (2026-12-24).
  `Sky::with_clouds(Clouds::new(cover).drifting(heading, speed))` lays a layer of broken cloud
  over an atmosphere: it fills about `cover` of the sky, crowds toward the horizon as a layer
  over a round world does and is lost into the haze there, drifts on its own wind, and is lit by
  the scene's sun as that sun reaches it — reddened when low, brightest where the cloud is thin
  toward the sun (the silver lining), darker where cloud stands in the sun's way and where it is
  thick — and by the sky from above. It is part of the sky (`atmosphere_sky` in `common.wgsl`), so
  it is behind the scene, in water's reflection and in every glossy surface's, and a rough surface
  takes it as its share of the dome. One layer, flat, drawn and not simulated; it casts no shadow
  on the ground. It rides the two slots of the scene block an atmosphere left free (the horizon
  colour's green and blue), so the block is the size it was. About 1.8 ms of a 1920×1080 frame in
  Karayel, where water reflects it over half the screen. Tests:
  `clouds_ride_the_atmosphere_s_free_slots`; on a GPU,
  `clouds_fill_their_share_of_the_sky_and_the_water_reflects_them` (`crates/gizmo/tests/ocean.rs`).
- **A surface sways in the wind: `Renderer::set_wind`, `Wind`, `MeshRenderer::sway`.** Nothing in
  the engine moved a vertex but a skeleton, and a game's surface shader says what a fragment is,
  not where a vertex goes: a sail stood as stiff as a board in a nine-metre wind (Karayel,
  2026-12-24). A `Wind` (a heading, metres a second, how gusty) blows over the scene; a mesh whose
  `MeshRenderer::sway` is above zero has each vertex carried out along its normal and a little
  down the wind — by ripples a few metres long that run down the wind, stronger as gusts pass —
  as far as that sway times the vertex's weight, its colour's alpha (1 unless painted; 0 pins
  it: a sail's edge on its yard, a leaf's stem). It is drawn, not simulated: one function of
  place and time in the vertex stages of the G-buffer, the lit forward shader and the shadow
  passes, so the shadow is the swayed surface's, and evaluated again at the last frame's time for
  its motion vector. Never more than twice the sway, by which the instance's box is widened for
  culling. Lit surfaces only (`Pbr`, a game's `CustomSurface`); normals are not re-derived. The
  sway rides `InstanceRaw::texture.w` above its two flags; the wind is `SceneUniforms::wind`
  (the block is 3 328 B fixed, 914 lights its ceiling) and `ShadowVsUniform::params.yzw`. Tests,
  on a GPU (`crates/gizmo/tests/sway.rs`, `--ignored`):
  `a_hung_sheet_sways_in_the_wind_and_its_pinned_edge_stays` (carried down the wind and moving;
  hung as made in still air and with no sway) and `a_swaying_sheet_s_shadow_sways_with_it` —
  each fails with its pass's displacement switched off; `an_instance_s_sway_rides_above_its_flags`,
  `the_wind_is_uploaded_as_its_velocity_and_gusts`. Not pinned by a test: the motion vector. The
  shadow test is the desktop path's: the forward-only path draws that scene with no sun shadow on
  the wall at all, wind or none (not looked into).
- **A fleet rides the sea that is drawn: `afloat_on_sea_system`, `Afloat::pose_on`.** An `Afloat`
  hull read a swell of its own — two sines — whatever water was drawn under it. On a `Sea`, the
  one `Renderer::set_water` draws, a hull's height is the sea's under its bow, stern, sides and
  middle, and it pitches and rolls to the slopes between them; its own `swell` and `water_y` are
  not read. Test: `a_hull_on_a_sea_sits_on_that_sea`.
- **A glTF's `KHR_materials_diffuse_transmission` is read.** Its factor — how much of the light on a
  thin surface's far side comes through — is `Material::subsurface`; a sail or a leaf exported with
  it came in as opaque as a wall. The extension's colour and textures are not read (what comes
  through takes its colour from the base colour). Test: `diffuse_transmission_extension_is_read`.
- **Water carries a wake and takes the sun's shadow: `Renderer::set_wake`, `water::WakePoint`.**
  A ship crossed the ocean and left it as it found it, and lay on it without a shadow: the water
  shader had foam only where a crest broke or the surface met something, and never read the
  shadow maps (Karayel, 2026-12-24). `set_wake(&[WakePoint])` lays up to `MAX_WAKE_POINTS` (64)
  patches of white water — a place on the surface, a radius, a strength — which the surface
  draws as foam, broken into streaks that drift, densest at a patch's middle; a game drops them
  along a hull's track and lets them widen and fade. The uniform carries the circle that holds
  them all, so water outside it pays one comparison. And the sun's light on the water — its
  glitter, the light through the crests, the foam's brightness — is weighed by the cascades'
  visibility at the still surface's plane, as a lit mesh's is, so a hull's shadow lies on the
  water beside it. Tests, on a GPU (`crates/gizmo/tests/ocean.rs`, `--ignored`):
  `a_wake_whitens_the_water_where_it_is_laid` and `water_takes_the_sun_s_shadow`, both of which
  fail with the shader's term switched off; and `a_wake_is_packed_with_the_circle_that_holds_it`.
- **Water is an ocean: `Renderer::set_water`, `gizmo::renderer::water::{Water, ocean_grid}`.**
  `MaterialType::Water` drew a pale sheet: four fixed waves placed by the mesh's own coordinates
  (two tiles did not meet), a constant for the sky it reflected, Phong for the sun, nothing of
  what lay under it, and no surface that reached the horizon (Karayel's first frame, 2026-12-24).
  A `Water` is the frame's water: its waves are a `Sea`, placed in world space — so what is put
  at `Sea::height` is at the surface that is drawn; it reflects the scene's own sky
  (`scene_environment`) by Fresnel's weight and the sun as a glitter path (GGX, the waves a pixel
  cannot resolve averaged into roughness instead of sparkling); it has a body — the deep colour,
  light through the crests toward the sun, and, drawn blended (`albedo.a < 1`), the scene behind
  it bent by the surface and absorbed over `clarity` metres, red first, so a hull's underwater
  lines and a shore's shallows show and fade; and foam where a crest is pulled sharp and where the
  water meets what stands in it. The frame behind a blended water surface is captured as glass's
  is. `ocean_grid(cell, inner, rings)` is a watertight flat grid, fine round its centre and twice
  as coarse ring by ring (eight rings round a 64-cell middle reach four kilometres in 100 000
  triangles), each vertex marked with its ring's cell size so a ring is not moved by waves too
  short for it. The default `Water` is the four waves the shader carried. Tests, on a GPU
  (`crates/gizmo/tests/ocean.rs`, `--ignored`): `what_is_put_at_the_sea_s_height_is_at_the_drawn_surface`
  (32 markers 3 cm over it show, 32 as far under it are covered; on water drawn from another sea
  they are not), `water_mirrors_the_sky_it_is_under`, `water_shows_what_is_under_it_and_hides_it_with_depth`;
  and `an_ocean_grid_is_watertight_and_faces_up`, `the_water_uniform_is_what_the_shader_declares`.
- **The sky that lights the scene can be seen, and can be an atmosphere: `Sky::background`,
  `Sky::atmosphere`.** `Renderer::sky` lit the scene and was what it reflected, and was never
  drawn: the background was the camera's clear colour unless an HDR panorama had been loaded, so a
  game matched the two by hand, and a sky that changes across the dome had nowhere to show. A sky
  with `background` set is drawn behind the scene, with the sun's disc where the scene's sun
  stands. `Sky::atmosphere(haze, ground)` is the sky an atmosphere makes of that sun — Rayleigh and
  Mie single scattering over the relative air mass (after Preetham, Shirley and Smits), evaluated
  per direction in the shaders, no table: blue overhead, pale at the horizon, a glow round the
  sun, reddening as it goes down. One function lights, reflects and is the background. Test:
  `the_sky_that_lights_the_scene_is_behind_it`.
- **A sea is one description for what draws the water and what floats on it: `gizmo::math::Sea`.**
  The water that was drawn and the water hulls rode were unrelated: the surface shader summed four
  waves written into it, and a floating hull read two sines of its own (`Swell`) — a ship never
  sat on the wave under it, and a game could change neither (Karayel, 2026-12-24). A `Sea` is up
  to sixteen Gerstner waves (`Wave`: direction, length, amplitude, steepness, speed) over still
  water at a level: `height`, `normal` and `velocity` at a world point and time, `displacement`
  of a point of still water, and `packed` for a shader. `Sea::from_wind(heading, speed, level)`
  is the sea a steady wind raises — twelve trains in the proportions of a fully developed sea's
  spectrum, as high as the wind makes it (0.5 m at 5 m/s, 2.1 m at 10, 4.8 m at 15), never
  folding over itself. Tests: `the_height_asked_for_is_on_the_drawn_surface` (to 3 mm under a
  gale's sea), `the_normal_is_the_slope_of_the_height` (which caught the usual sum-of-normals
  formula leaning a tenth where waves cross), `a_wave_travels_the_way_it_points`,
  `a_wind_sea_is_as_high_as_its_wind_and_does_not_fold`, `a_sea_packs_its_waves_for_a_shader`.
- **A `NavGrid` in the XY plane: `NavGrid::with_plane(NavPlane::Xy)`.** The grid was the world's
  XZ plane and nothing else; the engine's 2D is drawn and simulated in XY, so a side-on game
  handed the grid its points turned on their side and turned every waypoint back (Kazma's bats,
  2026-12-22: `(x, y)` → `(x, 0, −y)`, in two functions). A grid now lies in a `NavPlane`. What
  follows it: every `*_world` call, `world_to_grid` / `grid_to_world`, the routes (`find_path`,
  `find_smooth_path`, `smooth_path`), a `FlowField`'s routes, the new `centre_on` and
  `fitted_on`, and the rebuild from the physics world. What does not yet: `NavAgent` steering,
  separation, avoidance and crowd flow still move agents in XZ — on an XY grid the navigation
  system leaves them alone and says so once; ask the grid for routes and walk them. Tests:
  `a_grid_in_the_xy_plane_finds_the_same_routes_on_their_side` (raw, straightened and flow-field
  routes equal an XZ grid's with Y and Z swapped),
  `a_grid_in_the_xy_plane_is_fitted_and_rebuilt_in_its_plane`.
- **A tile is mirrored, turned and nudged in its cell: `Tilemap::set_transform`, `TileTransform`.**
  Every tile was drawn upright where its cell is. One grass tile repeated is a visible stripe, a
  corner piece needed its three turns drawn into the tileset, and a block about to fall could be
  tinted but not shaken (Kazma, 2026-12-22: "no flip, turn or offset per tile"). A tile now
  carries a `TileTransform` — `flip_x`, `flip_y`, `quarter_turns` clockwise, an `offset` in the
  map's plane — kept with its cell like a tint and allocated on first use; `TileTransform::variant(n)`
  is one of the eight ways a square tile sits, for a hash of the cell. A transformed tile is hung
  by its centre in the middle of its cell, so a turn keeps it there; untouched tiles are queued
  exactly as before. Tests: `a_tile_transform_mirrors_turns_and_moves_that_tile_only`,
  `a_turned_tile_covers_its_cell` (fails when the tile is turned about the corner it hung by).
- **A sheet packed into an atlas animates: `SpriteAnimation::within`, `Sprite::set_frame_in`,
  `Tilemap::tileset_region`.** The frame arithmetic took the whole image for the sheet, so a walk
  cycle packed beside other images showed slices of the atlas, and an animated sheet — or a
  tileset — had to stay an image of its own: one more texture and one more draw call per kind
  (Kazma, 2026-12-22, read from the code; 2026-12-24 its rock, bat and mole share one atlas).
  `within(region)` takes the part of the image the sheet is, as `SpriteRegion::uv_rect` gives
  it; `set_frame_in` / `with_frame_in` and `sheet_frame_in` are the same for a still frame, and
  `tileset_region` for a tilemap's tileset. Tests:
  `an_animation_inside_an_atlas_region_stays_inside_it` (fails without it: frame 0 is the
  image's left quarter), `a_tileset_in_an_atlas_region_is_cut_from_the_region`.
- **A widget of the game's own keeps ←/→: `gizmo::ui::SidewaysKeys`.** `UiNavigation::sideways`
  is "this frame's left/right steps for the focused element", and on any element but a `Slider`
  or a `Dropdown` — spared by name — the press that gave the step also moved the focus to the
  next element: Kazma's mine rows (2026-12-24: ← → picks the seed) changed their seed and lost
  the focus in one keystroke. An element carrying `SidewaysKeys` keeps the focus while the
  arrows, the d-pad's or the stick's left and right are pressed; up, down and Tab still move
  it. Test: `a_widget_that_takes_the_sideways_keys_keeps_the_focus` (fails without it).
- **A character climbs: `CharacterController::climbing`.** While the game sets it — it knows where
  its ladders are — the land step applies no gravity and `target_velocity.y` is the climbing speed,
  up or down, with X and Z the walk they always are; at a zero `y` the character hangs where it
  is. It stands on the ground it climbs down to, a jump can fire from anywhere on the climb
  (cleared in the step that asks for it: a climber's vertical speed is the one asked for), and
  letting go leaves the usual coyote grace. On land `target_velocity.y` did nothing, so a ladder
  was the game rewriting the character around the step — `gravity` zeroed and put back, `Velocity`
  written by hand each step, the coyote timer refilled so that the jump off still fired. Found
  writing Kazma (2026-12-23). Tests: `a_climbing_character_moves_at_the_speed_asked_and_hangs`,
  `a_climber_jumps_off` (fails without the grace the climb keeps: the jump asked for after a
  second on the ladder never fires).
- **A bad network between a client and its server, on purpose: `client_server::link::ConditionedLink`.**
  A UDP relay that delays, jitters, loses and duplicates what crosses it (`NetworkConditions`:
  seconds one way, a share lost), for the authoritative half of `gizmo-net` — the rollback half had
  `LoopbackTransport`, this half had nothing, and prediction, reconciliation and interpolation only
  do anything when the network is bad. Clients connect to `link.addr()` as if it were the server:
  real sockets, the real netcode handshake, its timeouts. Time is the caller's (`update(dt)`, no
  thread, no wall clock) and the losses are seeded, so twenty seconds of a cut cable run in
  milliseconds and the same run loses the same datagrams. It reads nothing it relays, so it stands
  in front of the rollback transport as well. Tests: `gizmo-net/tests/conditioned_link.rs`.
- **The server steps a client's inputs once, in order, and by the clock: `prediction::InputLedger`.**
  Stepping a player with every input the moment it arrives hands the player's clock to the network
  and to the client; `kovala`, the reference server and Tepiş all did. Over a link of 80 ± 15 ms
  inputs arrived swapped and the acknowledgement went backwards (Tepiş: 222 corrections in 12 s,
  35 m of them); a duplicated input was a second step; three inputs a frame were three times the
  speed; and none-then-three in a tick drew every other client a player that stood and jumped
  (0.47 m in a frame for 0.12). `receive` keeps an input that is newer than the last stepped and
  not already waiting; `take(dt, step)` hands back what to step this tick. What a hold-up delivers
  together waits its turn — that wait is the buffer for the next hold-up — and past `slack` the
  player hurries (`hurry`, 1.5×) instead of jumping, on time it did not use before (`burst`).
  After: no corrections in any of five networks, the other player's step off by 0.002 m.
- **A client sends what is not acknowledged again, and does not reconcile against a state that was
  overtaken.** `ClientPredictor::unacknowledged(n)`: the newest `n` pending inputs, to send every
  frame — sent once, a lost datagram was a lost step (5 % loss: 35 corrections in 12 s).
  `ClientPredictor::accepts(tick)`: `false` for a state older than one already reconciled, whose
  replay would run over a queue the newer one has trimmed. **The first input is tick 1, not 0**
  (`ClientPredictor::new`): a server that has processed nothing says `last_processed_input: 0`, and
  while that was also the first input's tick, every session over a link slower than a frame opened
  with a correction (and the reference server never stepped the first input at all).
- **The server's timeline, for a client: `client_server::clock::ServerClock`.** `observe(server_time,
  local_time)` for each message, `now(local_time)` for the server's time by the fastest recent
  crossing, `spread()` for the jitter it has seen. `SnapshotInterpolator` asks for "the same clock
  as the snapshots" and nothing gave a client the server's, so games stamped snapshots with the
  moment they arrived and drew the network's unevenness: states made 16.7 ms apart arrive 0–47 ms
  apart over 80 ± 15 ms. The estimate closes on a new value gradually and never skips; a state can
  be newer than `now`, and is then carried back. Tests in `clock.rs`: a steady runner through
  jitter and 5 % loss is drawn within 6 % of a frame's step on the timeline, and more than a whole
  step off by arrival.
- **A client that leaves says so, and one whose connection is over is quiet.**
  `NetworkClient::disconnect` (and dropping the client) tells the server, which frees the place at
  once; unsaid, the server found out fifteen seconds later and the player stood on the pitch that
  long. `is_disconnected` and `silence()` (seconds since the server was last heard) are what a game
  needs to say "waiting" and to try again. `update` and `send_packets` leave a finished connection
  alone: a game that went on driving a timed-out client was warned twice a frame for as long as it
  ran, and a timeout itself is no longer a warning. `NetworkClient` now implements `Drop`, so its
  fields can not be moved out of it. All found writing Tepiş's second stage (2026-12-22); `kovala`
  and the reference server use the ledger, the resend and the clock.
- **A predicted player carries the game's own state, and an input the game's own buttons.**
  `PredictedState::extra` (four numbers: a cooldown, a charge, a facing) travels back from the
  server in `ServerMessage::PlayerState`, and the replay starts from it; `PlayerInput::buttons`
  (bits, the game's to name) goes with the tick it was pressed on —
  `ClientPredictor::add_input_with`. A replay runs the game's step from the acknowledged state, so
  everything the step reads has to be in that state: with position and velocity alone, a dash on a
  cooldown had nowhere to keep the cooldown and a reconciliation fired it again (in the test: 11 m
  where the server had 6). An input was two axes and `jump`. `PredictedState::new(position,
  velocity)` and `Default` for the games that need neither. `PROTOCOL_ID` 7 → 8: the payload's
  layout changed. Found writing Tepiş (2026-12-21); `kovala` and the reference server pass the new
  field through. Test: `a_cooldown_in_the_predicted_state_survives_reconciliation` (fails when the
  replay drops the server's `extra`).
- **A floored car leaves the line.** The wheel's spin solve took the car for standing still and
  found the force a wheel alone balances at, nearly `T/r`; the car then left faster than the
  wheels driving it (one tonne, four driven wheels: the car 0.17 m/s in the first step, the treads
  0.03), and the next step the tyres, slipping backwards, braked as hard as they had pushed. A
  floored car stood shaking at idle for a second or more — the harder the engine and the grippier
  the tyres, the worse (Toz: 1 km/h after a second of full throttle; and a launch that came and
  went with the car's centre of mass). The solve now counts the chassis moving under the same
  force (`F = (F₀ + k·dt·r·T/I) / (1 + k·dt·(r²/I + c))`, `c` the contact's inverse effective
  mass shared among the grounded wheels), and a wheel the traction control holds pushes with the
  solved force, not with the curve's peak at the held slip — the engine's torque is all there is.
  Toz's car: 34 km/h after the first second, 0–100 in 3.2 s (was 4.2 s at best), a full stop from
  60 km/h in 10.8 m (was 12.3 m). Test: `a_floored_four_wheel_drive_car_leaves_the_line` (1.7 m/s
  after a second without the chassis term, over 5 with it).

  This is the root of the launch figures in the entry below ("a lower target chokes the launch"):
  they were this fault, not the traction control's target.
- **A vehicle's traction control is its own to set, and it lets a sliding car's wheels turn.**
  `VehicleTuning::traction_control_slip`: `Some(0.2)` (the default) is what the model had built in
  for every car, another figure holds the driven wheels at that slip, `None` switches it off. And
  the slip is allowed against the speed of the tyre's contact whichever way it moves, not the speed
  along the wheel alone: a car going sideways at 15 m/s had its driven wheels held to 0.1 m/s under
  full throttle — "as if stuck", said the player (Toz, 2026-12-20). Driving straight nothing
  changes. Test: `a_sliding_cars_driven_wheels_may_spin` (fails against the speed along the wheel).

  Measured on Toz's car (900 kg, four-wheel drive, 420 N·m), which is why the switch exists — the
  default was not changed, and these are open: with the control on, throttle and steering held
  for a second at 80 km/h leave the car sliding at 39° (110 km/h: 53°), off at 4° (8°); and with
  it on a lower target chokes the launch (0.1: 1 km/h after a second of full throttle; 0.2:
  26 km/h; off: 27) — standing still the wheel is allowed `target × 0.5` m/s of spin.
- **A terrain grips by what is painted on it.** A wheel took the friction of the collider it
  touched — one number per collider, so a painted terrain (one heightfield) drove the same on its
  gravel, its grass and its rock; `GroundPaint` knew which layer was where and physics never asked
  (Toz, 2026-12-20). A heightfield may now carry its ground's dynamic friction per sample
  (`Collider::with_heightfield_friction`, saved with the shape), a wheel reads the surface where it
  touches (`Collider::dynamic_friction_at`, through both wheel queries), and a painted field makes
  such a collider from one friction per layer (`HeightField::collider_with_friction`). Rigid-body
  contacts still use the collider's one material. Tests:
  `a_heightfield_has_the_grip_of_the_ground_at_a_point`, `a_wheel_has_the_grip_of_the_ground_under_it`
  (fails reading the material), `a_painted_fields_collider_grips_by_its_paint`.
- **Gizmo Studio: what is typed into the editor is not typed into the game.** Under ▶, while a text
  field of the editor has the keyboard (the hierarchy's filter, an inspector field), the game has
  none (`EditorState::typing`, `Input::release_keyboard`, new): a name typed into the filter walked
  the player about. Tests: `the_game_sees_the_pointer_over_its_panel_and_only_that`,
  `releasing_the_keyboard_leaves_the_mouse`.
- **Gizmo Studio: a click on another panel is not a click in the game.** Under ▶ a game was given
  the window's mouse with only the position moved away when the pointer was off the Game panel: its
  UI was not hit, but its buttons, motion and wheel were the game's all the same — a click on the
  inspector fired the game's weapon, or locked the cursor in a game that takes it for mouse look
  on a click. Off the panel the game now has no mouse (`Input::release_mouse`, new), unless it
  already holds the cursor. Tests: `the_game_sees_the_pointer_over_its_panel_and_only_that`,
  `releasing_the_mouse_leaves_the_keyboard`.
- **Gizmo Studio: a game hooked into it plays and stops cleanly.** Three things found playing a
  third-person game (Fenerci) under ▶, 2026-12-20:
  - **No editor gizmo is made under ▶.** A camera's or a light's gizmo carries a box collider for
    picking; under ▶ the game's own camera got one — an invisible 0.8 m box riding on it, in the
    game's physics. A camera that sweeps for walls behind the player found its own box, moved in,
    the box followed, and it ended 0.3 m from the player's back. Test: `no_gizmo_is_made_under_play`.
  - **⏹ gives the editor its look back.** The renderer is one for the edited and the play world, and
    a game's fog, sky, bloom or tone curve stayed on the editor's view after ⏹.
    `Renderer::look()` / `set_look()` (`renderer::look::RendererLook`) take and put back what a
    game sets as plain values; the studio takes it before the game's setup and puts it back after
    ⏹. Tests: `a_look_put_back_is_the_look_that_was_taken`, `stop_hands_the_editors_look_back`.
  - `GIZMO_PLAY_AT_FRAME=40` (or `40,200`): the ▶ button pressed at those frames — an unattended
    look at a game under ▶ and at the editor after ⏹, with `GIZMO_SCREENSHOT`.
  And ▶ no longer warns of a missing camera where a hooked game is about to make one.
- **The editor has File › Quit.** There was no way out in the editor itself: a window opened
  borderless (`GIZMO_MONITOR`, a desktop without title bars) has no close button, and the studio
  could only be killed. With unsaved changes the first choice arms it and says so; the second quits.
  Tests: `quitting_with_unsaved_changes_takes_two_choices`, `the_editors_quit_closes_the_application`.
- **The Game panel says when the scene has no camera.** It showed its render target all the same
  — black, nothing being drawn into it — in edit mode and after ▶ alike, and the placeholder that
  explains was only for a panel with no texture, which the studio never is (a game's level opened
  in the studio, its camera made in code: ▶ gave a black screen, 2026-12-20). The host reports
  `EditorState::game_camera_missing`; the panel then names the reason and what to do, and ▶ on
  such a scene warns in the console. Tests: `a_scene_without_a_camera_is_said_not_shown_black`,
  `a_game_camera_that_is_gone_or_bare_is_missing`.
- **The editor: the scene that is open is the one that loaded, and a load that fails destroys
  nothing.** Three ways to lose a scene file, found opening a game's level in Gizmo Studio
  (2026-12-20):
  - Only the file dialog recorded which scene is open (`EditorState::scene_path`). A scene opened
    from the asset browser, dropped on the viewport or from a menu left the path of the one before
    it — and Ctrl+S, and the autosave, wrote the new scene over the old file. A loaded scene now
    becomes the open one, with nothing unsaved.
  - The open scene was cleared *before* the file was read: a missing or unparseable file left an
    empty scene under the old path, for the next save to write over that file. The file is read and
    parsed first; a load that fails leaves the open scene, its path and its unsaved flag as they were.
  - Two pieces of code serviced the same requests, and in the studio the wrong one won: the app
    loop's `editor_runtime::process_scene_requests` ran straight after the UI and took every save,
    load and clear the toolbar, the menus and the asset browser asked for, so the studio's own
    handling — which refuses them under ▶ (the world is then the play world) and records asset
    identity — only ever saw Ctrl+S. A host now claims the requests with the
    `editor_runtime::SceneRequestsHandledByHost` resource, and the studio does.

  Also: "new scene" forgets the path in the app loop's handling too (the studio's did), and the
  status bar no longer stays on "loading". Tests: `a_loaded_scene_is_the_one_a_save_writes`
  (studio), `the_open_scene_is_the_one_that_loaded`, `a_host_that_handles_scene_requests_keeps_them`
  (app) — each fails without its fix.
- **`gizmo-studio path/to/level.scene` opens that scene** (`gizmo_studio::run_opening`,
  `app::scene_argument`). The studio could open a scene only from inside it.
- **A hand-written `MaterialDesc` may name only what it changes.** `"MaterialDesc":
  "(albedo:(1.0,0.2,0.1,1.0))"` in a scene file now reads, the rest the default's (`#[serde(default)]`
  on the struct). The first thirteen fields were required, so that line failed and the entity came
  up without its material. Test: `a_description_with_only_its_colour_reads` (fails without it).
- **`Color::to_srgb_hex()`** — the inverse of `Color::srgb_hex`, which had none (`to_hex` writes
  the linear channels, the inverse of `hex`): a colour read from a scene can be written back as the
  code it was authored with. Test: `an_srgb_hex_code_reads_back_as_written` (every 8-bit value).
- **A scene or a prefab in a mounted pack loads.** `SceneData::load_into*` and `load_prefab*` read
  the file through `gizmo_core::vfs` — the pack a browser or an APK mounted, the disk on the
  desktop. They read with `std::fs`, so a game that keeps a level in a scene file could not load it
  in the browser, where every other loader of the engine already could. Test:
  `a_scene_in_a_mounted_pack_loads` (fails with `std::fs`).
- **`AnimationClip::new(name, tracks)`.** The struct is `#[non_exhaustive]` and had no constructor,
  so a game keying a clip in code (a cutscene's camera move) had to start from `default()` and
  assign the fields. Doctest on the function.
- **A lost GPU device is noticed, and said.** `Renderer::device_lost()` (new module
  `gizmo::renderer::device_loss`) reports what the GPU said when it took the device away, and the
  windowed loop asks before each frame and stops with it. Until now nobody asked: a game went on
  drawing with a dead device and died some frames later wherever a call happened to check — in the
  browser, a `createBuffer` panic claiming a 64-byte buffer was "too large" (Fenerci on the web,
  2026-12-20, Chrome on Linux with only a software WebGPU adapter: the browser destroys the device
  at the first `getCurrentTexture`). The message now names the cause and, in the browser, what to
  do. Tests: `device_loss::tests::a_renderer_knows_its_device_is_gone` (fails without the watch),
  `a_loss_reads_as_what_happened`, `device_loss_tests::a_lost_device_stops_the_loop_saying_why`.
  The web demo's page shows an error that comes after the first frame too (it removed its own
  message box once the canvas appeared, and the error handler then threw), with the engine's words
  instead of the browser's `unreachable`.
- **A baked level wears its lightmaps in the browser.** `gizmo::lightmap::wear_baked` and
  `KeptLightmaps` are there on `wasm32` (new module `gizmo::lightmap_kept`; baking itself stays a
  desktop job), and `KeptLightmaps::load` reads through `gizmo_core::vfs` — the mounted pack in the
  browser, the disk on the desktop. Before, the whole `lightmap` module was desktop-only and the
  list was read with `std::fs`: a game that wears a bake did not compile for the web, and would
  have come up unlit had it compiled. Test: `a_baked_list_is_read_back_as_it_was_written` (now also
  from a mounted file; fails with `std::fs`).
- **`CharacterController::swim_climb`: out of the water onto a ledge.** The swim mode does not
  climb, so a pool with a rim could only be left where its bottom rose to wading depth, and every
  shore needed stairs or a ramp built in. A swimmer pushing against a ledge whose top is no more
  than `swim_climb` above the water (0, off, by default), flat enough and with room to stand, is
  put on top of it; a higher wall is still a wall, and a swimmer on its way down (diving) is not
  hoisted onto the shelf beside it. Test: `a_swimmer_climbs_out_onto_a_bank_within_its_reach`.
- **`CharacterController::crushed`: caught between a moving body and what is behind.** A body
  moving into a character pushes it out of the way; when there is no way, the body it is still
  inside (by more than 10 cm) is reported here each step, for the game to decide what a crusher
  does. Test: `a_character_squeezed_against_a_wall_is_reported_crushed`.
- **`ReverbZone`: a place with its own acoustics.** A box around an entity inside which the game
  is heard through a `Reverb`, coming up over the first `fade` metres inside its faces; the
  spatial system sets the mix's reverb while the listener is in one and takes it off on the way
  out (`ActiveReverbZone` says which). A game could only call `AudioManager::set_reverb` itself;
  a level had nothing to place. With no zone heard, a reverb set by hand is left alone. `Reverb`
  is now serializable, and `ReverbZone` is saved in scenes. Test:
  `a_reverb_zone_is_heard_from_inside_it`.
- **`Tween::with_dwell(seconds)`: a rest at the end of each pass.** A ping-pong turned round the
  instant it arrived and a loop jumped back at once, so a platform that waits at its stops or a
  sliding door that stays open a moment needed a state machine in the game. A repeating tween now
  rests at the end of every pass (a ping-pong at both ends); saved with the scene. Test:
  `a_repeating_tween_rests_at_the_end_of_each_pass`.
- **Navmesh links: ways across that are not walked.** A `NavMesh` knew walkable ground and
  nothing else, so two floors joined only by a lift, a ladder or a drop were two meshes and no
  path crossed (Fenerci's guards could not follow the player up a lift). `NavMesh::add_link(
  NavLink::new(from, to).both_ways().with_cost(metres))` says the crossing is there and what it
  costs; `find_route(from, to)` plans over walking and links and returns a `NavRoute` whose
  `links` say which legs are not walked (`link_into(index)`), so the game does the crossing — wait
  on the lift, play the climb. `find_path` stays on foot. Test:
  `a_route_takes_a_link_where_walking_cannot_or_costs_more`.
- **`ballistics`: where to throw.** `gizmo_physics_core::ballistics::launch_velocity(from, to,
  speed, gravity, Arc::Low | Arc::High)` is the velocity that lands a projectile on a point at a
  given speed (`None` past its range), `launch_velocity_in(from, to, seconds, gravity)` the one
  that lands it at a given time. An enemy that lobs a stone, a turret, a grenade's preview arc
  each solved the quadratic themselves (Fenerci's slinger asked: three throws from 12 m and 5 m
  up, three hits on a standing target). Tests:
  `both_arcs_land_on_the_target_at_the_speed_asked_for`, `a_timed_throw_lands_on_time`, and the
  doc examples.
- **A bake kept by name: `keep_baked`, `wear_baked`, `KeptLightmaps`.** `bake_lightmaps` names its
  pictures by entity id and hash and writes them on the materials it baked; a scene file keeps
  that, but a level built by a function comes back next run with new entities and nothing that
  says which picture is whose, so a game wrote its own manifest (Fenerci, 50 lines).
  `gizmo::lightmap::keep_baked(world, &baked, stamp)` lists each named receiver's picture,
  intensity and resolution under its `EntityName`, with a `stamp` the game gives to tell a stale
  bake; `KeptLightmaps::save` / `load` keep it as `<dir>/lightmaps.json`; `wear_baked(world, &kept)`
  puts receiver and lightmap back on the entities of those names. Tests:
  `a_kept_bake_is_worn_by_the_entities_of_its_names`, `a_baked_list_is_read_back_as_it_was_written`.
- **`SaveData`: a value kept with the version of its shape.** `get` reads a struct whose fields
  changed as `None`, the same as no save, and the next write buries what a player had; a game
  wrote its own `version` key to tell the two apart (Fenerci). `set_versioned(key, version,
  value)` keeps `{"version": n, "value": …}`; `get_versioned` answers `Versioned::Current`,
  `Other { version, raw }` (another release's, as stored and still in the save; a plain `set`
  value is version 0), `Missing` or `Unreadable`; `migrate(key, version, convert)` converts a
  version the game knows and keeps it at the new one, and leaves one it does not know untouched.
  `version_of(key)`; `save::Value` is `serde_json::Value`. Tests:
  `a_versioned_value_tells_its_release`, `migrate_converts_what_it_knows_and_leaves_the_rest`.
- **`synth::{Noise, LowPass, seamless_loop, mix}`: the parts a longer sound is built from.**
  `Blip` makes a one-shot; a wind, a fire or a hum made sample by sample needed a seeded noise, a
  filter, a loop that turns without a click and a way to lay sounds over each other, and a game
  wrote all four itself (Fenerci, 40 lines). `Noise` is the generator `Wave::Noise` already drew
  from (same samples), `LowPass` a one-pole filter by its corner in Hz, `seamless_loop` crossfades
  a sound's overhang into its start, `mix` sums and clamps. Tests:
  `a_low_pass_keeps_the_slow_and_softens_the_fast`, `a_seamless_loop_turns_where_the_sound_went_on`,
  and the doc examples.
- **Clip markers: named moments in a skeletal clip.** Where a swing starts hurting, where a stone
  leaves the hand, had to be copied out of the animation into the game as numbers, and went stale
  the first time the clip was retimed (Fenerci kept `SWING_WINDOW` and `THROW_RELEASE` by hand).
  `AnimationClip::markers` (`ClipMarker { name, time }`, `with_marker`, `marker(name)`,
  `markers_between`) is read from a glTF animation's `extras.markers` — `{"name": seconds}`, what
  Blender writes for an action's custom property with *Include → Custom Properties* on (the
  `gltf` crate's `extras` feature is now enabled) — and `AnimationStateMachine::passed_markers()`
  lists the ones the last `advance` passed: each once, a looped clip's every round, a one-shot's at
  its very end too, the incoming clip's during a fade, mirrored when playing backwards.
  **Breaking:** `AnimationClip` has a new public field; a struct literal adds
  `markers: Vec::new()`. `AnimationPlayer` does not report markers. Tests:
  `markers_are_met_once_by_steps_that_follow_each_other`,
  `a_machine_reports_the_markers_its_playhead_passes`, `markers_are_met_playing_backwards_too`,
  `a_clips_markers_come_from_its_extras`.
- **`AudioListener`: the ears on an entity.** The spatial mix heard from the camera alone, so a
  third-person game heard a fire beside its hero as if from the camera five metres behind (Fenerci:
  5.1 m from the ears, 0.9 m with the component on the hero). `gizmo::systems::audio::listener`
  now puts the ears on the first entity carrying `AudioListener`, with its velocity for Doppler;
  the camera still turns them, so left and right stay the screen's. Saved in scenes. Test:
  `an_audio_listener_puts_the_ears_on_its_entity`.
- **`Locale::untranslated(language)`: the keys a table lacks.** A key only another table had fell
  back silently, and `Locale::missing` never listed it, since the lookup found it: a game's
  Turkish players read English and nothing said so (Fenerci). It lists the keys some other table
  has and that language's does not, a count's forms counted as one string, without anyone having
  looked them up, so a test can check every table before play. Test:
  `a_key_only_another_table_has_is_untranslated`.

- **`gizmo_ai::navmesh` — a navigation mesh in three dimensions.** `NavMesh::build(triangles,
  settings)` / `NavMesh::from_physics(world, settings)`: triangles voxelised into columns, a floor
  where a surface is no steeper than `max_slope` with `agent_height` free above it (a column holds
  several: the ground under a bridge, and the bridge), neighbours linked within `max_climb` (a stair
  step links, a wall top does not), the area eroded by `agent_radius`, cells merged into convex
  rectangles. `find_path` is A* over them, the funnel, then a walk along the cells' links that drops
  every corner the agent can go straight past; waypoints carry the floor's height.
  `nearest_point`, `is_walkable`, `polygon_outlines` (to draw it). `static_triangles` reads every
  shape (spheres, capsules, cylinders and cones as twelve-sided prisms; a plane is cut to `bounds`).
  The `NavGrid` is untouched and still what `NavAgent` drives. Fenerci's level (40 m square, ramp,
  stairs, a bridge over a walkway) builds in 16 ms into 193 polygons, and its character controller
  walks the path to all three floors.
- **`gizmo_renderer::asset::read_gltf_clips(path)` — a file's animation clips without a GPU.** The
  clips `load_gltf_scene` gives a spawned model, and nothing else is made: a headless run builds the
  same `AnimationStateMachine` from the same file, so logic timed by a clip (Fenerci's roll lasts as
  long as its clip) is tested headless. Tests: `read_gltf_clips_tests`.
- **`AnimationStateMachine::advance(dt)` → `MachineStep`.** The machine's clock — playhead, the
  fade in flight, triggers, transitions, the fade's end — as a method, out of the posing driver,
  which now calls it.

### Changed

- **Ten thousand animated fish are within a 60 Hz frame on the processor** (two threads, side by side, which had 29 and 24.5 ms
  of it; now 12 to 16 and 13 to 15; i5, Windows). What a crowd's mesh shows is read from one list (`CrowdFrames`,
  `Skeleton::crowd_lane`), not written to fifty thousand skeletons and copied with them; its clocks, its motion history,
  its list, the local matrices and the levels of the hierarchy are every core's work; large lists keep their memory from
  frame to frame. **Breaking:** `Crowd` is made by `Crowd::new`, and `Skeleton::crowd_frame` is only what a mesh shows
  before its root has played: read `Skeleton::crowd_lane`.
- **What goes up to the GPU goes through the system's memory**, on Vulkan: wgpu's staging buffers were the GPU's own
  memory wherever the processor can map that, written across the bus (`vendor/wgpu-hal.patch`). Eleven megabytes of
  instances a frame: 8.8 ms, now 1.0. Every upload gains by it. A crate published from here does not carry the patch;
  an application patches wgpu-hal as the root `Cargo.toml` does.
- **Each of the sun's cascades draws only what can shadow its own slice of the view** (`CasterSpace`,
  `csm::cascade_casters`), not all that lies over its map along the light: of a shoal up to half the casters fewer, by where the sun stands, and the same picture.
  **Breaking:** `shadow_culling::visible_runs` takes what says whether a box is drawn, in place of a frustum.
- `Query::lookup`: one entity after another, its archetype's columns looked up once for a run of them;
  `Query::par_extend_into`: a list of what every row that passes the query's filters gives, in order, by every core.
  `Uploads` (`gizmo_renderer::upload`): large writes to a buffer every frame, through memory that is kept, and
  `Uploads::write_each`, made straight into it.
- **A window's frame of ten thousand animated models is a quarter shorter** (16.3 → 12.2 ms, game and drawing side by
  side): what a crowd's meshes share is kept and not read again of each, its instances are made where the card copies
  them from, what changed is copied to the draw's world by every core, and the world matrices are worked out while
  the last frame is still being drawn (`RenderStage::ahead`), not with both sides waiting.
- `GpuFrames::frames_beside`: frames as a window makes them, the draw of one beside the game of the next, and how long
  each took. `GpuFrames::frame` gives each part the whole machine, one after another.

### Fixed

- **Walls and windows no longer light and darken at a step among many lamps.** A cluster kept 32 lights, a street put 97
  in one, and which were dropped changed with the camera. `MAX_LIGHTS_PER_CLUSTER` is 128 (1.88 MB of light lists, from
  553 KB).
- **The engine starts on an Adreno 618 again.** Since 2026-12-29 the particles' shader handed a matrix it was handed on to
  another function, which that phone's driver crashes on as the pipeline is made, and every renderer makes it. The test
  that looks for the shape reads every shader the phone's path composes now, and not six of them.
- **A game starts in 3 s on a phone where it took 29**, and its first lamp no longer stops it for 28: on the forward-only
  path a mesh pipeline is made when something is first drawn by it. All of the lit ones, over twenty, were made at the
  start and again whenever the scene's lights or probes were of another kind. Measured on an Adreno 618.
- **A renderer without a window can be made on a phone** (`Renderer::new_headless`, `GpuFrames`): it asked for the desktop's
  six bind groups, where the windowed one asked for what the phone has. Its second scene is the size asked for too, and
  not the window's budget.
- **A still camera's picture is still.** Thin bright things — a lamp in a floor, a gilt edge — blinked with TAA's jitter:
  its history is held more loosely where a surface does not move (not against the open sky, where a particle's tint and
  the clouds would come late), the reflection's march starts each pixel's steps at the same place every frame, and its
  glossy resolve weighs a bare lamp down.
- **A render scale taken up again shows the frame.** Lowered, raised and lowered again, the picture stood still: TAA went
  on reading a target that had been dropped.
- **On the forward-only path (the browser, a phone), views that see different lights are each lit.** The lit pipelines were
  built again for whichever view was drawn last, every frame: a lamp in one half of a split screen never lit it. They are
  built for all the frame's views together.
- **An absolutely positioned root node keeps its margins**: added to the inset beside them, taken from a root that spans
  the window, and `Auto` ones share what is left — `inset: 0`, `margin: Auto` and a size is the middle of the window. They
  were ignored on a root, where a child had them.
- **A `DrawDistance` in a split screen is each camera's own.** Every view went by the first camera's distances: the second
  player was shown the far stand-in, or nothing, of what stood beside them. A texture camera's view was the same.
- **A hidden decal is not drawn**, nor one on something hidden: decals did not ask, and a hidden car's number stayed on the
  road.
- **A menu answers every gamepad, not only the first.** `UiNavigation` and `InputBinding::captured_from` read the
  connected pad with the lowest id: a second player could not move the focus, press a button or bind a control.
- **A fast particle emitter leaves a trail and not a row of puffs.** What it owes for a frame is laid along the way it
  went in that frame, not put all in one place.
- **Particle emitters, texture streaming and `DespawnBelowY` on a child entity** go by its place in the world. They read
  its local `Transform`: a car's exhaust smoked at the origin, and a model far from the origin did not have its textures
  streamed in however near the camera was.
- **A sound or a reverb zone on a child entity is where it is.** The spatial mix read its local `Transform` as a place in
  the world, so a siren on a car's roof was heard beside the origin. It goes through the parents now; the Doppler shift
  is that of the body it is mounted on, for the listener too, and `SoundOcclusion` does not count that body as a wall.
- **A body on the open edge of a mesh** — the top of a wall one sheet thick — is pushed off past the edge, along both
  ends of what of it is under the body, where it was given the wall's face and its own whole depth behind that. It hung
  there, awake and going nowhere: 308 of 400 cars thrown at such a wall's top at 60 Hz and 170 at 120, for as long as
  they were watched; 7 and 5 now, for a quarter of a second at most. `TriMeshShape::EDGE_OPEN` is what `edge_kind` says
  of an edge with no triangle across it, which it called flat. `NarrowPhase::overlap_with_mesh` is new.
- **A dynamic body turns about its centre of mass**, wherever that is from its `Transform`. The solver took its velocity
  as the centre of mass's and the step then turned it about its origin, so a point the solver had stopped went on
  moving. A tumbling car with its centre of mass 0.4 m down hung in the air in mid-motion, for up to two seconds:
  59 of 300 throws at 60 Hz and 21 at 240, 3 of 1500 and none now. **A body with `RigidBody::center_of_mass` off its
  origin moves differently from before**; one with it at the origin, and a kinematic body, move as they did. A piece
  come loose from a broken compound leaves at the speed it had in it by the same rule.
- **A rod rolling fast no longer sinks into the floor**: of 200 thrown spinning at a floor 6 ended centimetres in it at
  the default 240 physics substeps a second and 39 at 60; none do. **And a top keeps its spin**: a tilted disk spun on a
  pivot lost 4.8 J of 160 in four seconds at 60 and its axis sagged to 67°; it loses 0.01 and nods between 30° and
  32.5°, alike at 60 and 240. Both are how a body with an axis of symmetry (a rod, a coin, a wheel, a square plate)
  turns, so such bodies' paths differ a little from before where they spin.
- **A thin body sliding and turning on a floor no longer hangs in the air mid-motion** at 60 or 120 physics substeps a
  second: 65 of 800 rods, plates and coins thrown spinning at a floor did at 60, none now. It did not happen at the
  default 240.
- **A stack of coins stands at 60 physics substeps a second**, as it did at 240: of sixty stacks of five 3 mm coins 58
  stand where 36 did, and 41 fall asleep where 5 did. The solver sweeps an island of thin bodies more at a coarse
  substep. Nothing changes where no body is thinner than 2 cm or, for such
  coins, at the default 240. At 30 a stack of coins still sinks.
- **An irradiance volume costs a pixel about half of what it did**: its probes are read four floats at a time. Three
  over a 1080p floor, RTX 3050 Laptop: 2.45 → 1.5 ms on the desktop's path, 2.9 → 1.6 ms on the forward-only one.
- **An irradiance probe inside a wall** no longer lights the rooms beside it with what it saw through the wall. It is
  found while the volume is baked and left out of the blend; `IrradianceState::read_buried` tells which.
- **Arrows and shapes in the egui overlay**: `→ ← ▼ ● ▸` and their like drew as empty boxes in its proportional text.
  The monospace face, which has them, now stands behind it, and with `bundled-font` the engine's Noto Sans too: `₺`.
  The editor no longer writes the eight signs no face of its had.
- **A particle stands in the fog of war where it is**, not where the ground behind it is: smoke from a chimney in
  sight was drawn black against unexplored ground, and an unseen fire's sparks in full light against seen ground.
  **Breaking**: `GpuParticleSystem::create_depth_bind_group` takes the renderer's `PostProcessState`. On a GPU:
  `cargo test -p gizmo-engine --lib a_particle_stands -- --ignored`.
- **A screen sprite on no UI node is painted on its `ZIndex`**, as a screen `Text` already was. It was always
  painted on layer 0, so a window drawn with sprites went under the HUD's labels, whatever its index said.
- **TAA costs a tenth to a fifth less, for the same picture.** What only temporal upscaling asks of the resolve is
  compiled in only where TAA upscales, and over open sky the nine positions around a pixel are no longer
  read: 0.47 to 0.38 ms under Karayel's evening sky, 0.45 to 0.40 on its bridge (1080p, RTX 4060).
- **The volumetric light has half the grain, and costs less.** Where a ray's samples stand was a random
  number, the same in every frame: a grain in dark air that TAA could not take out. Neighbouring rays now
  share a step out evenly between them, and with TAA on so do the frames, so that a march at a third of the
  frame's size (`set_march_divisor(3)`) is cleaner than one at half was. A bulb without a shadow is summed
  along the ray alone, a ray that ends near the eye takes fewer steps, and a frame of few lights no longer
  looks for its clusters: 0.52 to 0.38 ms in a room of lamps (Karayel's bridge, 1080p, RTX 4060).
- **A rough sea no longer opens along `ocean_grid`'s rings.** Each ring leaves out the waves its cells are
  too coarse to carry, and a point where two rings meet was moved by one ring's waves on one side and the
  other's on the other: thin black slits on the backs of a storm's waves. Such a point now carries the
  coarser ring's size on both sides.
- **Water is cheaper to shade**, its picture the same but for a step or two in one pixel of a thousand: the
  bubbles of its foam, the finer lace and the fine streaks are worked out only where they can show. With
  the wave sums tidied, 1.27 to 1.17 ms in Karayel at 1080p (RTX 4060).
- **A fluid's surface hung the GPU on Windows** with NVIDIA's 610.88 driver: the blur over its depth
  read its loop's bound from a uniform and never ended, and Windows reset the GPU under the game. The
  bound, which was always 16, is a constant now; the picture is the same.
- **Close surfaces flickered through each other far from the origin.** A vertex was projected from its
  world position by one matrix, whose terms cancel to centimetres of depth a kilometre out: a door's
  frame three millimetres before a wall showed it. Every pass that draws or tests the scene's depth
  goes through `gizmo::common::project` now, which takes the vertex from the camera first. On a GPU:
  `a_wall_does_not_show_through_a_plate_far_from_the_origin` (110 621 pixels at 1 km before, none now).
- **A level mirror's picture was whited out by fog that is not there.** It is drawn from the eye's
  image under the mirror, where a fog that thins with height is thickest, and the fog between the two
  was counted: from sixty metres up Karayel's island stood in the sea as a white cut-out. The capture's
  fog now starts at the mirror (`EnvironmentFrame::fog_floor`); the shader does no more work than
  before. A tilted mirror is as it was. Tests: `a_mirror_s_picture_has_no_fog_under_the_mirror`; on a
  GPU `a_mirror_seen_from_high_up_is_not_whited_out_by_the_fog_under_it`.
- **The sky shook, far from the origin.** Its line of sight was worked out from two points centimetres
  before the camera, in world coordinates and 32 bits: 900 m out it stood up to two pixels aside, by
  another amount under each frame of TAA's jitter. Solved from the view-projection's rows without
  their translation. Test, on a GPU: `the_sky_stands_still_far_from_the_origin`.
- **TAA did not follow the sky.** It writes no velocity, and its history was read from its own pixel, so
  the sky smeared as the camera turned and drifting clouds fell behind. The resolve now takes where the
  last frame saw the sky from (`TaaState::follow_sky`), its clouds' drift included: turning a pixel or
  two a frame, the sky was off by 1.46 of its own detail, now 0.15. Test, on a GPU:
  `taa_follows_the_sky_as_the_camera_turns`.
- **In a lee the surf is as little as the waves.** `Water::with_surf` whitened the water over a
  shoaling bottom to the same depth whatever the sea did there — and a `Lee` is where the sea
  does little. In Karayel (2026-12-25) the cove behind the island, whose waves are a tenth of the
  sea's, was a sheet of white from the beach out to a metre's depth: eighteen metres of it on a
  flat shore, seen from the beach. Surf now reaches to as small a share of its depth as the
  waves are of their height there (never less than three tenths), and is as much the fainter:
  the cove's shallows are clear water over sand with a line of lace at the edge; the open beach
  is as it was.
  Test, on a GPU (`crates/gizmo/tests/ocean.rs`): `surf_in_a_lee_is_as_little_as_its_waves` —
  mid-reach the lee's water is as with no surf at all, by the edge it has under a quarter of the
  open beach's white (it had all of it), and a lee of half the waves lies between.
- **A sky's clouds have no sharp-cornered patches in them; nor has the water's foam.** Seen in
  Karayel (2026-12-25): a square-cornered piece of cloud standing in a soft sky, a little off the
  sun, in every picture — it moved with the clouds. The clouds' noise (and the water's, the same
  code) gave each lattice point a value by a hash worked out in floats: `fract(p · 0.1031)` and
  two more products. A point is asked for by the four cells round it, each with its own
  expression (`i`, `i + (1, 0)`, …), and a compiler free to reorder each its own way gave one
  point two values — the hash turns a last bit's difference into any difference — so the cells
  round it did not meet. (An NVIDIA driver; the same arithmetic on a CPU has no such point, which
  is how it was told from a fault in the noise.) The hash is now worked out on whole numbers, as
  whole numbers, and has one answer. A sky's clouds stand elsewhere than they did, and so do the
  water's gusts and foam's breaks: the fields are as they were, their values are not. It costs
  what the old one did (Karayel's water pass: 2.85 ms before, 2.83 after).
  Test, on a GPU (`crates/gizmo/tests/ocean.rs`): `clouds_have_no_edges` — the sky all round in
  eight pictures, and nowhere a step from one pixel to the next with flat sky either side: 13 of
  255 before, in four of the eight; 4.3 after.
- **Water works out only what a pixel can show.** Measured in Karayel (2026-12-25, 1920 × 1080,
  RTX 3050 laptop), where the sea's pass was a quarter of the frame — 4.14 ms of 15.5 — by leaving
  one part of `water.wgsl` out at a time: the chop's eight trains 1.14 ms, twelve of the sea's
  sixteen waves 0.5, foam's two noises 0.3, the sky a mirror shows 0.3, the refraction 0.1, the
  shadow lookup 0.08; a fragment that returns a constant still cost 0.99 — the grid's vertices.
  Two of those were work no pixel showed:
  - **A chop train too short for the pixel is not worked out.** It gave nothing but its share of
    the roughness, which needs none of its shape — and most of a sea seen from a deck is such
    pixels. (The two longest trains, whose crests whiten, are kept to a footprint of four metres,
    where their whitecaps are gone.) The noise that bends the crests goes with them.
  - **Foam's noises are worked out where there is foam to break up**: a sharp crest, a whitecap,
    the water's edge on what stands in it, surf. Most of a sea has none.
  The pass went from 4.14 ms to 3.73; the picture is the same (mean difference 0.03 of 255 against
  the frame before, under the anti-aliasing's noise). No new test: nothing the eye or a test can
  tell changed, and `crates/gizmo/tests/ocean.rs`'s seventeen pictures hold it.
  The vertices are the game's to spend: `ocean_grid`'s doc now says what a grid costs (the same
  sea on a grid of 0.8 M triangles for 2.9 M lost nothing that could be seen and 0.8 ms).
- **Surf is laid where the bottom shelves up under the water — not along a hull, not many metres
  out to sea, not along the edge of a sea bed.** `Water::with_surf` took the bottom's depth as the
  eye's line through the water stood upright. Three things were wrong with that, all seen in
  Karayel (2026-12-24):
  - **A white stripe along a ship's side.** A wall standing in the water — a hull, a quay, a pile
    — is met by that line as near as a beach is. Surf is now for a face turned up: what is behind
    the water gives its face from its points under neighbouring pixels, and surf thins to nothing
    as that face stands upright. (What stands in the water keeps its hand's width of foam.)
  - **A band many metres wide off a beach seen from the sea, a narrow one from above.** From low
    over the water the line runs far under it and meets a shelving bottom far ahead, near the
    surface. The depth is now the one straight under the pixel, the bottom taken flat about where
    the line meets it — the same beach wears the same band from any height.
  - (And with that, made and closed the same day: a dotted white line along the edge of an
    island's sea bed, where the points under neighbouring pixels are metres apart or one of them
    is nothing and give no face. Where the depth jumps, no surf is laid.)
  Tests, on a GPU (`crates/gizmo/tests/ocean.rs`), each failing without its part:
  `surf_leaves_a_wall_standing_in_the_water_alone` (the water before a wall was 0.67 of 1 with
  surf and 0.24 without), `surf_reaches_no_further_seen_from_low_over_the_sea`,
  `the_edge_of_a_sunken_floor_draws_no_surf` (1 508 pixels whitened).
- **Mirrored water takes its clouds from its capture, not twice a pixel from the sky.** Water
  with a `PlanarReflection` lays its capture over the sky each face reflects for itself, where the
  capture shows something that is not the sky it would mirror — and worked the sky out twice to
  do it, once along the face's own reflection and once along a flat mirror's. With clouds in the
  sky (`Sky::with_clouds`) that was the cloud field twice for every pixel of water, over half the
  screen: 1.1 ms of a 1920×1080 frame in Karayel. Both are now the clear sky: the clouds are in
  the capture, count there as what stands over the water does, and come from it as a ship's
  reflection does. The frame went from 16.9 to 15.8 ms and the water looks as it did. Water
  without a mirror reflects the clouded sky as before. Test, on a GPU:
  `mirrored_water_shows_the_clouds_it_is_under` (`crates/gizmo/tests/ocean.rs`).
- **A particle ends in the tint its emitter asked for.** `ParticleEmitter::color_end` — "tint at
  death; fading out is done by ending at zero alpha" — reached nothing: a GPU particle carried one
  tint, so it kept the one it was born with all its life and was faded out over the last fifth of
  it, whatever the emitter said. Smoke and spray could not thin as they aged (they stood at full
  alpha and then went), and fire that should redden never did. `GpuParticle` has a `color_end`,
  the record is 80 bytes (five `vec4`s; the end tint is vertex location 5, as 4 is the quad's
  corner), and the draw goes from the one tint to the other over the particle's age; the fade in
  over the first tenth and out over the last fifth stays, whatever the tints. **A `GpuParticle`
  written out by hand needs the new field**: `color_end` the same as `color` is what it had (the
  engine's own, the demos' and `dunya`'s rain are written so). An emitter's particles change
  with this — they now do what `color_end` says: the default preset's fire reddens and thins from
  birth. Found writing Karayel's spray (2026-12-24). Tests:
  `an_emitter_s_particles_carry_both_its_tints`; on a GPU,
  `a_particle_goes_from_its_first_tint_to_its_last` (`crates/gizmo/tests/particles.rs`), which
  fails with the tint held.
- **On the forward-only path an atmosphere lights by its day.** That path lights and reflects by
  a cube of the sky, drawn again only when what the sky depends on changes (`EnvInputs`), and a
  set sky's inputs left the sun out — right for a hand-set gradient, which has no use for it,
  and wrong for `Sky::atmosphere`, which is made of the sun's light: its cube was drawn with no
  sun in the sky, so every surface was lit by the atmosphere's night at noon, and a sun that
  moved never drew the cube again. (The sky behind the scene was right: it is worked out per
  pixel.) An atmosphere's inputs are now the sun as well, and its clouds, whose drift counts in
  steps of a twentieth of their layer's height so that clouds going over do not draw the cube
  again every frame. Found adding clouds for Karayel (2026-12-24); wrong since the atmosphere
  went in. Tests: `only_what_the_environment_depends_on_redraws_it` (extended); on a GPU,
  `an_atmosphere_lights_by_its_day_while_the_sun_is_up` (`crates/gizmo/tests/ocean.rs`), which
  measured a floor at 0.14 of 1 under noon and under night alike on the forward-only path, and
  0.51 against 0.14 on the deferred.
- **A wake is bands of foam over churned water, not discs of white paint.** A wake was round
  patches, each drawn alone: a trail was scalloped unless its patches were crowded, a bow's arms
  were a row of separate discs, and the foam was one flat white with a hard edge — "the foam is
  not real", Karayel's owner said (2026-12-24). A `WakePoint` can be `joined` to the one before it:
  the two are the ends of one band, its width and whiteness going from the one's to the other's,
  so a trail astern and the arms off a bow are three bands, however far apart their patches are
  (`joined` rides the radius's sign; a faded patch that a band runs from is kept as its end).
  Under and round the foam the water a hull has churned is milky with fine bubbles — the shallow
  colour, lit from above — half as wide again as the foam and outlasting it. Foam itself is lit
  by the sky and, where its face is turned to it, by the sun; it is uneven, brighter where its
  bubbles are piled; thin foam lets the water through; and it thins as a haze of streaks with a
  few threads in it, soft-edged, where it had thinned into wire. Tests, on a GPU
  (`crates/gizmo/tests/ocean.rs`): `joined_patches_are_one_band`,
  `a_thinning_wake_breaks_into_lace` (rewritten: a wake at half strength is broken, neither whole
  nor a dimmer sheet); and `a_band_s_patches_are_packed_joined`. The foam's look is judged by eye.
- **The sea's chop is not corduroy.** Under a `Sea`'s own trains the water shader drew ten plain
  sine trains, and plain sines side by side read as stripes. The chop is eight trains now, fanned
  about the wind, each coming in groups (its strength a slow noise that runs with it at half its
  pace, as wave groups do), its crests bent (its phase pulled about by another noise) and steeper
  than its troughs; where the breeze is laid on, the longest two break into whitecaps
  (`Water::with_foam` above zero). The water's own colour is lit by the sky near the horizon as
  well as overhead — a low sun's sky is dark above and bright round the edge — worked out at the
  vertices. And a wake's lace is pulled about and of unlike sizes, so that it is no honeycomb.
  Judged by eye, in Karayel; the tests that hold are the ocean's eight, which still pass.
- **The sky behind a mirror's capture is the sky, and water with a mirror is no longer dark and
  flat.** `Sky::background`'s shader took a pixel's line of sight from the camera to the far
  plane. A `PlanarReflection`'s capture is drawn through an oblique near plane, under which the
  far plane is somewhere else: the capture's sky came out as the ground's colour, and a sea that
  reflects by a capture (`PlanarReflection::water`) reflected that — it measured 0.16 ± 0.02 where
  the same sea without a mirror measures 0.24 ± 0.10 (Karayel, whose owner asked whether the
  water could not look more real, 2026-12-24). The line of sight is now taken through two points
  of it, whatever the projection does with depth. And the capture is what a flat mirror shows:
  right for what stands in the water, wrong for the sky, which each face of a rough sea reflects
  from its own direction. Water with a capture now reflects the sky as water without one does
  (`sky(R)`), and lays the capture over it only where the capture differs from the sky a flat
  mirror would show (in Karayel the faces' spread of brightness is 12.3 with it, 9.5 with the
  capture on every face). Test, on a GPU: `mirrored_water_reflects_the_sky_each_face_s_own_way`
  (`crates/gizmo/tests/ocean.rs`) — the sea with a mirror is the sea without, and a block
  standing in it is still reflected; it fails on the old background shader. The per-face sky is
  not what that test pins: the corrected capture alone passes it.
- **A glTF's vertex colours are read.** `COLOR_0` was dropped at import: every vertex of every
  model came in opaque white, so a model painted by vertex lost its colours, and nothing a file
  could carry reached a vertex's alpha — a game's surface (`SurfaceInput::vertex_alpha`), a
  swaying vertex's weight (`MeshRenderer::sway`). It is read now, four channels or three with an
  opaque alpha, and multiplies the base colour as glTF says. Of the 66 models in this repository
  and the games written against it two carry `COLOR_0` (Quaternius' deer and sheep), all of it
  white: nothing drawn today changes. Test: `a_primitive_s_vertex_colours_are_read`.
- **A mesh mirrored by its transform is drawn the right way out.** A negative scale hands the
  rasteriser every triangle wound the other way, and the engine did nothing about it: a
  single-sided mesh was drawn by its back faces (its front ones culled), a double-sided one had
  its normal turned away from the eye on both sides — the rasteriser's "front" taken for the
  mesh's back — and a normal map leaned the wrong way along one axis. Karayel's fore-and-aft
  sails, turned to the other tack by a scale of −1 across the ship, came out mottled and dark
  (2026-12-24). No pipeline changed: a mirrored instance is drawn from the same triangles wound
  back. An indexed mesh's index buffer now holds its triangles twice, as given and then wound the
  other way (`Mesh::mirrored_indices`; index memory doubles, the batch does not split); a mesh
  without indices — a triangle list, a changing mesh, a second detail level — is drawn through
  one shared buffer of `0, 2, 1, 3, 5, 4, …` (`MeshArena::reversed_triangles`). Which is drawn is
  decided where an instance's range already was, from the sign of its matrix's determinant
  (`kept::ranges`), so every pass that draws the batch — shadows, the prepass, motion, the
  G-buffer, forward — follows. A `MeshInstances` set is drawn in two hands, the
  copies its entity's transform and their own mirror between them apart from the rest (nearly
  every set is one hand, and pays one pass over its copies at upload). The vertex stages turn the
  tangent's handedness over under a mirror (`handedness_under`), for the bitangent
  `cross(M·N, M·T) = det(M)·M·cross(N, T)`. Not covered: a mirror that only a bone's matrix makes.
  Tests, on a GPU (`crates/gizmo/tests/mirrored.rs`, `--ignored`): `a_mirrored_box_is_the_same_box`
  (indexed, a triangle list, the second detail level; mirrored along each axis and all three),
  `a_set_s_mirrored_copies_are_the_same_boxes` (matrices and compact copies; one copy, every copy,
  the entity, both), `a_mirrored_double_sided_sheet_is_lit_from_its_lit_side`,
  `a_normal_map_leans_the_mirrored_way_on_a_mirrored_mesh` — each fails with its part switched off.
- **A wake thins into lace.** White water laid by `Renderer::set_wake` was a sheet that dimmed: at
  half strength the whole band was still white (it measured 1.0 of the way from open water to a
  fresh wake, everywhere). Foam is there or it is not: as a patch weakens, holes open at the
  middles of a drifting net's cells until only its threads are left (`foam_lace`, `foam_cover`
  in `water.wgsl`). And where patches overlap, the strongest counts, not their sum — a trail of
  them thins as each does instead of staying whole until the last has gone. The lace is worked
  out only where a wake lies (over a whole sea it cost a millisecond of a 1080p frame). Test, on
  a GPU:
  `a_thinning_wake_breaks_into_lace` (`crates/gizmo/tests/ocean.rs`), which fails on the old shader.
- **A lamp shows through a thin sheet as the sun does.** `Material::subsurface` let only the sun
  through: a lantern behind a sail, a candle in a paper shade lit nothing on the side turned from
  them. Point, spot, directional and rectangle lights now pass through as the sun's light does —
  in the sheet's own colour, spread from the far side, and shadowed a step toward the light, so
  what stands between the lamp and the sheet shows on it and the sheet's own shadow does not (a
  rectangle light as a point at its middle). Both paths. Test, on a GPU:
  `a_lamp_behind_a_sheet_shows_through_it` (`crates/gizmo/tests/thin_sheet.rs`), which fails
  without it.
- **A thin sheet lets the sun through, in its own colour.** `Material::subsurface` scattered light
  through a surface in one skin red, whatever the surface was — through a green sheet with the sun
  behind it the light measured (0.72, 0.48, 0.29) — and had no term for a sheet at all: it glowed
  only toward the sun, and with the sun off the line of sight a sail's unlit side was as dark as
  an opaque one's (0.238 against 0.238). What came through was also weighed by the shadow looked
  up for the surface's own light, pushed off along the shading normal: a sheet the sun meets at a
  slant lay half in its own shadow (Karayel's sails at sunset, 2026-12-24). What comes through now
  takes the albedo's colour, deepened as a longer path through a medium deepens it (skin still
  passes red, a leaf green, canvas a warm cream); a surface turned from the sun shows the light on
  its far side, spread as a matte surface spreads it; and that light's shadow is looked up a step
  toward the sun, off the surface's own depth in the map — so a sheet is not in its own shadow
  whichever face is seen, what stands between it and the sun still shadows the glow, and a thick
  body's far side, a step inside the body, stays dark. Both paths (`deferred_lighting.wgsl`,
  `shader.wgsl`, the per-vertex tier included). Tests, on a GPU (`crates/gizmo/tests/thin_sheet.rs`,
  `--ignored`): `a_sheet_lets_the_sun_through_in_its_own_colour`,
  `what_is_behind_a_sheet_shadows_the_light_through_it` — either face to the sun, the sun behind
  the sheet and aslant; both fail on the old shaders, and with the surface's own shadow lookup —
  and `a_thick_body_stays_dark_on_its_far_side`.
- **A low sun's sky is not olive.** `Sky::atmosphere` reddened the sun by Rayleigh and Mie
  extinction alone, and what was left of a low sun's light scattered into a green-grey dome — the
  corner of the sky away from a 10° sun measured (0.51, 0.56, 0.56). Ozone's absorption of
  yellow-green over the sun's path (the Chappuis band) is what keeps a twilight zenith blue; it is
  now in the sun's extinction. `the_sky_that_lights_the_scene_is_behind_it` asserts the far corner
  is bluer than it is green, which fails without it.
- **A character stands on a moving kinematic body where it is, not a step behind.** The
  character step runs before the rigid step and saw every body where the last rigid step left
  it; a kinematic body moves *in* the rigid step. A lift's passenger was a step of the lift's
  travel inside the deck going up and the same above it going down (4.2 cm at 2.5 m/s and 60 Hz —
  Kazma's lift, 2026-12-23), and sideways the carry read the body's `Velocity`, the last
  step's: the passenger was left a step behind when a platform set off and slid a step on when
  it stopped (5 cm at 3 m/s). The characters are now stepped against the kinematic bodies where
  this step will have put them — at a `KinematicTarget`, a step of `Velocity` on, or where a
  `Transform` was written — and carried and pushed by the motion of this step. Nothing stops a
  kinematic body, so that is no guess. Tests (`tests/character_lift.rs`):
  `a_lift_keeps_its_passenger_on_its_deck`,
  `a_sliding_platform_keeps_its_passenger_where_it_stood` (both fail without it, by those
  figures), each for a body moved by target, by velocity and by hand.
- **A control hint's arrows draw in the browser.** The bundled font (`bundled-font`, Noto Sans)
  has no arrows: "↑ ↓ ← →" — what a menu's hint line is made of — drew as four empty boxes in a
  web build, and correctly on every desktop, where the machine's own font has them (Kazma,
  2026-12-24). The feature now carries a second face, Noto Sans Symbols Regular 2.003 (146 KB,
  SIL OFL 1.1, `assets/fonts/OFL-NotoSansSymbols.txt`), and `Renderer::default_font` puts it at
  the end of the fallback chain: arrows U+2190–2199, circled digits and letters, Roman numerals,
  card suits, music notes. Not the geometric shapes (`▲ ▶ ●`), stars or check marks — those are
  Noto Sans Symbols 2, 672 KB, left out for the size of a web build. Test:
  `the_bundled_faces_draw_arrows` (Noto Sans alone lays each arrow out as its missing glyph).
- **The left stick moves the menu focus.** `UiNavigation` read the arrow keys and the d-pad only:
  a menu held with a thumb on the stick did not answer, and looked broken rather than
  unsupported. The stick pushed past half its travel is now a press in that direction — one
  step on the push, repeating while it is held there as a held arrow does, and sideways it
  steps a focused slider. Found writing Kazma's menus (2026-12-24). Test:
  `the_left_stick_walks_the_focus` (fails without it).
- **A looping `AudioSource` stops when its entity is despawned.** The audio frame walks the
  sources that exist; a looping one that was gone — despawned, its component taken off, its
  scene cleared — was not visited again, and its sound played on for the rest of the run: a
  bat's wings after the bat was killed (Kazma, 2026-12-23). Both halves of the frame now end by
  stopping the loops whose source is gone (`host::stop_orphaned_loops`). A one-shot still plays
  to its end: a shot's bang outlives the bullet. Tests: `a_loop_stops_when_its_source_is_gone`
  (fails without it), `a_one_shot_outlives_its_source`,
  `a_spatial_loop_stops_when_its_emitter_is_despawned`.
- **A sound on the right is heard on the right.** A 3D sound's two ears were handed to rodio's
  `Spatial` stage as they are, and that stage (0.22.2) gives each channel a share that grows with
  how much *farther* its ear is than the other: a sound on the listener's right came out of the
  left speaker, 4.4 to 6 dB the louder at any distance — every `AudioSource` and every `play_3d`.
  The ears had only ever been checked by geometry (the right ear is the nearer to a sound on the
  right), never by sound. The stage is now given the ears the other way round. Found writing
  Kazma (2026-12-23), a side-on game, by pulling the offline mix. Tests
  (`gizmo-audio/tests/spatial_sides.rs`): `a_sound_to_one_side_is_louder_in_that_ear`,
  `a_sound_that_crosses_over_is_heard_to_cross` (both fail without it: −6.0 dB).
- **A sound keeps its side at any pitch.** The bus converts a sound that is not at its own rate —
  one played at a pitch — span by span, and a stereo sound's first span ended between a left
  sample and its right: `Primed`, which takes a sound's start before it is connected to the bus,
  held back one sample of it where a frame was meant. From the second span on every frame was
  read one sample late, right as left. A flat sound panned hard right at pitch 0.97 came out
  left 0.337, right 0.106 (0 and 0.354 at pitch 1), and a 3D sound started at such a pitch was
  in the wrong ear; at 1, 0.5, 1.5 and 2 nothing showed, which is how it went unseen (Kazma
  plays each pick stroke at a slightly different pitch). `Primed` holds a whole frame. Test:
  `a_sound_keeps_its_side_at_any_pitch` (fails without it at eight of its twelve pitches).
- **A ray that meets a box on an edge reports the face it came through.** `Raycast::ray_box`
  read the normal back from the hit point — every face it lay within 1e-4 of, summed — so on an
  edge it was a diagonal: a ray straight down onto the rim of a floor's box came back as a 45°
  slope. Where a level is several colliders side by side (a tile map in chunks, each its own
  static body), a character whose step put its centre on a seam asked the ground for its slope,
  was told 45° by both boxes, and walked that step at 3.54 m/s of 5 (Kazma, 2026-12-23, the
  first time its ground was more than one collider). The normal is now the face of the slab that
  set the ray's parameter — the way in, or from inside the way out — and where two tie exactly,
  the one the ray is more head-on to. Tests:
  `a_ray_onto_an_edge_reports_the_face_it_came_through`,
  `a_character_keeps_its_speed_over_the_seam_between_two_floors` (both fail without it: a
  diagonal normal; the slowest step 3.54).
- **A body coming down on a character catches it, and so does a floor carrying it up into a
  ceiling.** A moving body that comes into a character pushes it aside, and one that has pushed it
  as far as it will go is named in `CharacterController::crushed`. That was sideways only: a body
  meeting the character from above or below was passed over as "not a sideways push" and never
  counted, so a door closing on the character in its doorway came down through it and `crushed`
  stayed `None` — Kazma's gate (2026-12-23), which was to crush the miner under it and did
  nothing. Such a body still pushes nothing (there is no sideways way out to give), and is now
  counted with the side it presses from; the character's own step settles the rest: caught under
  a body coming down when it stands on something, caught on one coming up when what is over its
  head stops it. A lift in the open is not crushing. Tests:
  `a_body_coming_down_on_a_standing_character_is_reported_crushing`,
  `a_floor_rising_under_a_character_catches_it_only_against_a_ceiling` (both fail without it).
- **A trigger goes on reporting the body that has fallen asleep in it.** `trigger_events` says
  `Persisting` for every substep an overlap lasts — and it was the narrow phase that said it,
  which does not look at two bodies at rest. A crate asleep on a pressure plate went unreported
  from the step it slept, with no `Ended` either: a game holding a gate open "while the plate
  reports something on it" saw the plate let go (Kazma, 2026-12-23: the boulder pushed onto the
  plate slept there, and the gate came down). The dormant pair's `Persisting` now goes out with
  the others', in id order. Test: `a_body_asleep_in_a_trigger_is_still_reported` (fails without
  it: asleep from frame 31, unreported in 568 of 600 steps).
- **A sprite sheet plays in a frame that is not drawn.** `SpriteAnimation` was advanced by the draw
  path alone (`prepare_frame`), so in a headless frame (`HeadlessFrames`, a game's `--test`) it
  stood on its first frame for good, and what a game waits on `SpriteAnimation::finished` for — an
  explosion to remove when its sheet has played, a blow to land on a swing's last frame — never
  came. It is now one of the frame clocks (`advance_frame_clocks`), with tweens, typewriters, the
  screen fade and the skeletal state machines that had the same gap until 2026-12-20; a drawn
  frame advances it once, as before. Found writing Kazma (2026-12-22). Test:
  `a_sprite_animation_plays_in_headless_frames` (fails with the call taken out: frame 0, not
  finished).
- **A tile is drawn from its own texels: the cells beside it in the tileset do not show along its
  edges.** A bilinear sample at the edge of a part of an image — a tile, a frame of a sheet — is
  half the texel beyond it. Drawn larger than it is, or at its own size off whole pixels, every
  tile of a `Tilemap` over a `SpriteFilter::Linear` tileset had a line of its neighbour in the set
  along each edge: a map filled with one green tile from a set of four showed red and blue on
  34 130 pixels of a 1920 × 1080 window (1.6 %), in lines the length of the map (Kazma,
  2026-12-22). The sprite queue now pulls a part's edges in to the centres of its outermost
  texels — of the mipmap level its size on screen samples, so it holds drawn smaller too
  (`keep_within_part`); after it, 0 pixels. An edge that is the image's own is left alone, and so
  is a `Nearest` image. A part is drawn from a hair less of itself than before (half a texel a
  side at its own size). Tests: `a_tile_of_a_filtered_tileset_shows_none_of_the_cells_beside_it`
  (GPU; fails with the pull taken out: blue 75 of 255 at 48 pixels),
  `a_part_of_a_filtered_image_is_sampled_from_within_itself`.
- **A body asleep on a collider that changes shape under it wakes.** Two bodies at rest — a static
  one and a sleeper — are not looked at: the contact they had is kept as it was. A collider can
  change with neither moving: a tile dug out of a level's grid (`grid_collider`,
  `tilemap_collider`, rebuilt), a wall that grows. While the new shape's bounds still reached the
  sleeper the pair stayed where it was, and a boulder slept on in the air over the tile dug from
  under it (Kazma, 2026-12-22). A support taken away whole, or moved, had always woken what stood
  on it. Now a body at rest whose collider is another than it was has its pairs tested by the next
  step: a contact that is gone ends and wakes its sleeper, a new one (a wall grown into a sleeping
  ball) wakes the sleeper to be pushed out, and one that is still there leaves it asleep — a
  second ball on the part of the level that did not change never wakes. A sleeper whose own
  collider changes wakes too. Finding the change compares the collider with the physics world's
  copy, so the three shapes that hold shared data (`TriMeshShape`, `HeightfieldShape`,
  `ConvexHullShape`) now ask first whether they are one allocation: a level's mesh is equal to its
  clone without being read. Tests: `gizmo-physics-rigid/tests/reshaped_support.rs` (each of the
  three parts fails one of them when taken out), `gizmo-physics-core/tests/shape_equality.rs`.
- **A moving body no longer pushes a character into the wall behind it.** The push took no
  notice of standing geometry: a character between a sliding wall and a fixed one was moved
  into the fixed one. It now stops where the character's own walking would. Same test as
  `crushed` above.
- **A swimmer floats where the game says, and comes ashore from there.** The character
  controller floated a swimmer with its **centre** on the surface — the upper half of the body out
  of the water in a lake of any depth — and nothing set it. `CharacterController::swim_depth` is
  how far below the surface the centre floats (0, as before, by default); the wading depth follows
  the depth the feet then float at, so the swimmer stands on a shelf its feet reach instead of
  swimming sunk into it. And a swimmer that finds its feet is settled on the ground: what was left
  of the buoyancy's upward speed kept the land step's snap from running, and it stood sunk into
  the step it had drifted over, unable to climb the next (Fenerci's cistern stairs). Tests:
  `a_swimmer_floats_at_its_swim_depth`, `a_deep_floating_swimmer_comes_ashore_up_steps`,
  `a_deep_floating_swimmer_stands_on_a_shelf_its_feet_reach`.
- **A body moving into a character pushes it out of the way.** The character controller stops a
  character at what it walks into, but saw the scene as a snapshot: a kinematic wall, door or
  cart moving *into* a standing character went straight through it (Fenerci's sliding cover:
  0.65 m into the player, who did not move). Before each step a character overlapping a body
  that has a velocity is moved out of it, sideways, by the overlap; bodies at rest push nothing,
  other characters do not push, and a floor rising under the feet is still the ground snap's.
  Tests (`tests/character_shoved.rs`): `a_wall_sliding_into_a_character_pushes_it_along`,
  `a_wall_that_stops_short_moves_nothing`, `a_body_at_rest_pushes_nothing`.
- **A character can be in the physics world: `CharacterController` + a kinematic `RigidBody`.**
  A character was a collider the rigid-body world left out, so a thrown stone flew through a guard
  and no world query saw a character (Fenerci, phase 4). Giving it `RigidBody::new_kinematic()`
  almost worked, by accident, through the path for a kinematic body moved by hand: on its first
  step the body was moved again by the controller's velocity (a falling character fell twice that
  step), the velocity of each move was written over the controller's own, and the capsule arriving
  at walking speed knocked a 10 kg crate to 3.9 m/s and a 500 kg one as easily, past `push_force`.
  The step now knows a character's body: it stands where the controller put it, with no velocity
  of its own for contacts, and the controller's `Velocity` is written back untouched. A character
  with a body moves bit for bit as one without, pushes crates as one without, stops a ball, and is
  hit by queries unless they exclude it. Tests (`tests/character_body.rs`):
  `a_character_with_a_body_moves_as_one_without`,
  `a_character_with_a_body_pushes_crates_as_one_without`,
  `a_ball_bounces_off_a_character_with_a_body`,
  `queries_see_a_character_with_a_body_unless_told_not_to`,
  `a_teleported_character_does_not_launch_what_it_lands_on`.
- **A sound placed in the world plays without the game calling anything.** `audio_spatial_system`
  was opt-in, so an `AudioSource` a `SimpleApp` game added stayed silent until the game called it
  itself every frame (Fenerci's fires). It now runs with a game's frame — `RenderWorld::prepare`
  (a `SimpleApp` window, `GpuFrames`) and `HeadlessFrames::frame`, through `game_audio_frame` —
  wherever the world has an `AudioManager`. Not with the editor's frame: a stopped editor keeps its
  manager and would play the edited scene's ambience. Calling it again in a frame changes nothing.
  Tests: `a_sound_placed_in_the_world_plays_without_the_game_calling_anything`,
  `a_drawn_frame_plays_the_sounds_placed_in_the_world`.
- **A stretched box's lightmap goes where its faces are big.** A receiver's second UV set was laid
  out on the source mesh alone, so a `standard_cube` scaled into a 40 × 1 × 40 floor gave its six
  faces equal squares: the top, the face anyone sees, got a ninth of its map, stretched forty to one,
  beside its 1 m sides (Fenerci, phase 6). `LightmapReceiver` now carries `layout_scale`, written
  from the entity's world scale by `sync_lightmap_layout_scales` (with the frame's clocks, and first
  thing in `bake_lightmaps`); the loader lays the mesh out at that scale and again when it changes,
  and a bake waits (`NotLoaded`) for a layout made at another size. The mesh's vertices are not
  touched. `AssetManager::receiver_mesh` and `receiver_vertices` take the scale, and
  `LightmapReceiver` is no longer `Eq` (it holds floats). Tests:
  `a_receiver_is_laid_out_at_its_entity_s_scale`,
  `a_receiver_is_given_its_world_scale_to_be_laid_out_at`, and
  `a_receiver_from_a_mesh_source_bakes_after_the_loader_lays_it_out` (now also rescaled).
- **A hitbox with no fighter reports its hits.** `hit_detection_system` skipped every `Hitbox` not
  under a `FighterController`, though its docs said a trap or a projectile drove its own flag: a
  thrown stone, a spike trap, a swing an action game times by its animation never reported a
  `HitEvent` (Fenerci). Such a box is now live while its `active` is on and reports with its own
  `damage` and `move_name`, each victim once until it is switched off (the new `Hitbox::struck`,
  not saved), and never strikes a hurtbox under the same top of its `Parent` chain. Tests:
  `a_box_with_no_fighter_reports_each_victim_once_while_it_is_on`,
  `a_box_with_no_fighter_spares_its_own_body`, both failing before the change.
- **A skeletal state machine with no skeleton runs.** The only thing that moved an
  `AnimationStateMachine` was the driver that poses a `Skeleton`, so one without — every one in a
  headless run, `HeadlessFrames` — stood still: its playhead never moved and its triggers were never
  taken, and a game's animation-timed logic (a roll over when its clip is, a hit when the swing
  lands) could not be tested without a GPU (Fenerci). The frame clocks (`advance_frame_clocks`, run
  windowed and headless alike) now advance every machine without a skeleton
  (`gizmo_renderer::advance_unposed_state_machines`); the posing driver keeps the others. Regression
  test: `a_state_machine_without_a_skeleton_runs_on_the_frame_clock`, failing before the change.

- **`FixedPhysics` steps characters with `physics` alone.** Its controller step (characters, vehicles,
  boats, fighters) was behind the facade's `physics-dynamics` feature while `CharacterController` is
  not: a game built with `physics` added a character and it stood in the air, never fell, never moved,
  and nothing said why (Fenerci). The app's `PhysicsPlugin` already stepped them with `physics`, and
  `gizmo-app/physics` already built `gizmo-physics-dynamics`, so the facade's `physics` now takes it
  too and nothing new is compiled. `physics-dynamics` still gates the facade's re-exports
  (`gizmo::physics::vehicle`, `character`, `ragdoll`). Regression test:
  `fixed_physics_steps_a_character`, failing under `--no-default-features --features
  window,render,physics` before the change.

## [0.15.0] — 2026-12-15

Two days since `0.14.0`, for the release of `gizmol` built on it, its first with a page in a browser:
impostors hidden behind others are passed over on Metal and DirectX 12 as on Vulkan, and a frame drawn
without a window can be read back in a browser. The MSRV is unchanged (**1.96**), and nothing public
was changed or removed.

### Added

- `GpuFrames::read_back`: the last frame's pixels, to be awaited. A browser's GPU answers a read only
  once the page's script has given the browser its turn, so `capture`, which waits for the answer,
  cannot be had there; on a computer the future is done when first asked, and `capture` is now it,
  waited for. `gizmol` draws a page's pictures with it, on the window's device
  (`Renderer::new_headless_with_device`, then `GpuFrames::on_renderer`).

### Changed

- Impostors hidden behind others are passed over on Metal and DirectX 12 too, before their fragments are
  worked out, as on Vulkan: naga and wgpu-hal are patched (`vendor/`) to write the early depth test the
  impostors' fragment shaders allow for Metal (`[[depth(greater)]]`) and DirectX (`SV_DepthGreaterEqual`),
  and to say those devices have `SHADER_EARLY_DEPTH_TEST`. A crate published from here does not carry the
  patches; an application that wants it patches naga and wgpu-hal as the root `Cargo.toml` does. On
  GitHub's Mac, Apple's graphics through its virtual machine, `gizmol`'s HIV-1 capsid (2.4 million atoms)
  took 36.2 → 33.1 ms a frame space filling and 58.5 → 56.2 in balls and sticks, the programs before and
  after taking turns three times; every picture the same, byte for byte, there and on WARP, which draws
  on the processor and no faster.

### Fixed

- `GpuFrames::frame` in a browser: it timed its parts with `std::time::Instant`, which panics on
  `wasm32-unknown-unknown`; it reads `gizmo_core::time::Instant` now, as the frame profiler does.
- An impostor's quad is drawn nearer than its shape by a hundred-thousandth of how far away it is too,
  besides a thousandth of the shape's reach. For thin sticks far away, a virus's seen whole, the
  thousandth was less than float rounding takes off a pixel's depth, and a GPU that tests each pixel's
  depth before the shader (AMD's, by Vulkan; Apple's and WARP once they could) dropped a few pixels that
  showed: 10 of 1.6 million of `gizmol`'s capsid in balls and sticks on AMD's, none on NVIDIA's coarser
  test. The occlusion cull's depth (`impostor_cull.wgsl`) moves with it.

## [0.14.0] — 2026-12-13

Three days since `0.13.0`, most of them on drawing very many copies of a few shapes, as a molecule
viewer does: meshes and instance sets kept compact, here and on the card (`MeshData::compact`,
`MeshInstances::compact`), copies drawn as the spheres and cylinders they stand for
(`MeshInstances::with_impostor`), and those hidden behind others culled on the GPU
(`MeshInstances::with_occlusion_culling`). Also lines round what is drawn, frames without a window on
any adapter, and a game that is a script through and through. The MSRV is unchanged (**1.96**). The
minor moves because `MeshInstances::instances` gives a `Cow` now: read **Changed** before upgrading.

### Added

- **`MeshInstances::with_occlusion_culling`: impostors hidden behind others are not drawn** (2026-12-12).
  A set of impostors that asks for it is tested on the GPU each frame against the depth drawn, and only
  the copies that show are drawn (`gizmo_renderer::impostor_cull`). In two steps, as GPU-driven
  renderers do it, so that nothing that shows is left out: the copies that showed last time, and are in
  view, are drawn first, with the rest of the G-buffer; the depth is made into a pyramid, each texel the
  farthest of the four below it; every copy is tested against it — its nearest depth, where its quad is
  drawn, against the farthest anywhere it could cover — and marked for the next time, and one that shows
  and was not drawn is drawn in a second G-buffer pass. The draws are indirect. The copies drawn are
  written in the set's own order, each step in three dispatches (decide and count a workgroup at a time,
  sum the counts up, write), so that a picture is the same every time: counted in with atomics, where two
  copies are at the same depth, now one showed and now the other. In `gizmol`, a virus's 2.4 million
  atoms space-filling 14.6 → 7.8 ms of the graphics card's a frame on an RTX 3050 laptop; as balls and
  sticks, where most copies show, it would cost more than it spares (10.2 → 17), which is why a set
  asks. For a compact set of two copies or more, drawn as impostors on the full path, where the device
  has `INDIRECT_FIRST_INSTANCE` and `Renderer::cull_impostors` is on (it is by default); elsewhere every
  copy is drawn, as before. The same picture culled or not, and from a new world to the byte, a wall
  hiding all of it drawing none (`culled_a_set_draws_what_it_does_whole_and_leaves_out_what_is_hidden`,
  `what_a_wall_hides_is_not_drawn`); `SetCull::drawn` reads what each step drew back. Saved with a scene
  only where set.

- **`MeshInstances::with_impostor`: each copy drawn as the round shape it stands for** (2026-12-12). A
  set of `Impostor::Sphere` or `Impostor::Cylinder` is drawn into the G-buffer as one quad a copy —
  four corners, no vertex buffer — each of whose pixels is the shape where that pixel's ray meets it,
  with its depth, its normal and the UVs the engine's sphere and capped cylinder have there: round
  however near it is, and as cheap however many copies there are. The ray is cast in the copy's own
  space, so its transform may scale, turn and shear it. Next to the fine meshes it stands for, through a
  perspective camera and an orthographic one, 12 and 19 pixels of 16 384 differ by more than 3 of 255,
  at the edges (`an_impostor_draws_what_a_fine_mesh_does`). What has no G-buffer pass to be drawn in —
  a shadow, the forward-only path — and a material that is not opaque lit PBR, or a set that is cut,
  is drawn as the set's mesh, as before; an impostor is always drawn once (no depth prepass), and a
  copy whose bounding ball holds the eye is left out. Each quad is drawn at the depth of its shape's
  nearest point, and no pixel of the shape writes one nearer: so the camera's planes cut away no more of
  the quad than of the shape, however close they hug it, and where the device has
  `SHADER_EARLY_DEPTH_TEST` (Vulkan, GLES; asked for where the adapter has it) the impostors' fragment
  shaders are allowed an early depth test (`greater_equal`), and a pixel behind what is drawn is dropped
  before it is shaded. naga's WGSL writer has no words for that, so there the G-buffer's module is
  handed to wgpu as naga's IR (wgpu's `naga-ir` feature,
  `pipeline::shaders::load_shader_composed_early_depth`). A quad's vertices hand its fragments only
  where they are and which copy they are of, and the fragments read the rest of the copy themselves:
  what vertices hand on was the most a frame spent where copies are a pixel or two, more than working
  their pixels out; so on the full path the instances' group is seen by the fragment stage too. In
  `gizmol`, a virus's 2.4 million atoms as balls and sticks 46.9 → 10.0 ms of the graphics card's a frame
  on an RTX 3050 laptop, in licorice 41.8 → 9.1, space-filling 26.0 → 10.1 (from the side the
  measurement had turned it to; from the side it opens on, 14.6) — and every one round, where the meshes
  that fitted were as coarse as octahedra. A set's impostor is saved with its scene only where it has
  one, so a scene without one reads and writes as it did. `DeferredState::gbuffer_impostor_pipelines`;
  the motion bind group is now seen by fragment shaders too.

- **`Material::drawn_once`: no depth prepass for what is dense and cheap to shade** (2026-12-11). The
  deferred path draws every opaque lit surface twice, its depth alone first, so that the G-buffer pass
  shades each pixel once; a material drawn once is drawn into the G-buffer alone, writing its depth
  there, as a baked-lit one always was. Where the geometry is many times denser than its shading is
  dear — a molecule, a point cloud — that is faster: in `gizmol`, a virus's 2.4 million atoms as balls
  and sticks 77.5 → 46.9 ms of the graphics card's a frame on an RTX 3050 laptop, in licorice 69.1 →
  41.8, space-filling 28.7 → 26.0, its ribbons 12.6 → 8.9, its surface 30.8 → 23.5. The picture is the same but where two surfaces lie at the same depth (the prepass gives such a
  pixel to the last drawn, this to the first). `MaterialDesc::drawn_once` (`#[serde(default)]`),
  `with_drawn_once`, a checkbox in the editor's material inspector; the pipelines are
  `DeferredState::gbuffer_once_pipelines` and `SurfaceMaterial::gbuffer_once_pipeline`.

- **`MeshData::compact`: a mesh of millions of vertices in 28 bytes each** (2026-12-11). A
  `CompactVertex` is a place, a normal and a colour, to the bit as the packed `GpuVertex` has them, in
  28 bytes where a `Vertex` takes 104 and a `GpuVertex` 60 on the card; it is kept so, and written to the
  card as it is. What it has no room for — UVs, a skin, tangents, a lightmap's UVs — every pipeline reads
  as `Vertex::default` has it, from one default vertex bound beside the mesh, so no shader changed and
  the picture is the same to the byte. Uploaded as given, like a `changing` mesh, and the CPU keeps no
  copy of its triangles (`Mesh::cpu_vertices` is empty). In `gizmol`, a virus's ribbons (5.7 million
  vertices): 2.0 → 1.2 GB at their peak, 1239 → 997 MB on the card, a frame 14.8 → 12.8 ms; its surface
  2075 → 1299 MB on the card, a frame 42.7 → 32.0 ms. On the forward-only path it is written out in full,
  as a compact set's copies are.

  **Breaks:** the pipelines that draw meshes are `MeshPipeline`s, which make the second pipeline, for
  compact vertices, the first time a compact mesh is drawn; `SceneState::lit_pipeline` and the other
  getters, `CorePipelines`' and `DeferredState`'s fields and `CustomMaterial::pipeline` are of that type,
  and `MeshPipeline::for_mesh` gives the `wgpu::RenderPipeline` for one layout. `CustomMaterial::new`
  takes anything that is `Into<MeshPipeline>`, a game's own `wgpu::RenderPipeline` too, which then draws
  no compact mesh (`CustomMaterial::from_wgsl` makes one that does). `MeshData::vertices` gives a
  `Cow`, written out in full for a compact mesh; `vertex_count` counts them without.

- **`MeshInstances::compact`: a set of millions of copies in 32 bytes each** (2026-12-11). A
  `CompactInstance` is scaled, turned and moved, and coloured, in 32 bytes where a `MeshInstance` has 80,
  and is written to the graphics card as it is, where a full copy takes 176. Its place is kept as given,
  its scale and colour are 16-bit floats and its rotation four 16-bit fractions: beside the full set, a
  few pixels at the edges are others. Drawn by the engine's own lit, unlit, baked-lit and shadow shaders;
  one with a game's shader, a water's or a grid's is written out in full, as before, and so is every one
  on the forward-only path, whose shaders are unchanged. A virus of 2.4 million atoms as balls and
  sticks: 3149 → 973 MB on the card.

- **Lines round what is drawn (`Renderer::outline`, `gizmo_renderer::outline`)** (2026-12-11), as an
  illustrator inks a figure: where a surface ends more than `Outline::step` metres in front of what is
  behind it, `Outline::width` pixels wide and right beside the edge, so a thin thing keeps its width. What
  runs on as a plane has none across it, however edge-on it is seen. They are drawn over the opaque
  surfaces before anything blends, so glass covers them as it covers the rest and the temporal
  anti-aliasing smooths them, and once more round a see-through surface that shows its nearest layer alone
  (`Material::single_layer`). A line fades into the fog with its surface. Round what is lit: what is unlit
  has none, and the forward-only path, which has no G-buffer to tell the two by, draws no lines.
- **`GpuFrames::with_settings`** (2026-12-11): sets the renderer before each frame without a window, as
  `RenderWorld::with_settings` does in one.
- **`GpuFrames::on_any_adapter`: frames with no window, on a software adapter too** (2026-12-11).
  `GpuFrames::new` refuses one, since what it times is nothing a player sees; but a picture is as
  good drawn by the processor, and a cluster's node or a CI runner has nothing else. Same frames,
  no check.
- **A machine with OpenGL alone is told it has no graphics driver to draw with** (2026-12-11). The
  renderer took its adapter there, and then panicked in the first pipeline: the desktop path's
  shaders cannot be made for OpenGL. `WGPU_BACKEND` is read without a window too, and still picks
  whichever is asked for.
- **Renderers without a window share one `wgpu::Instance`** (2026-12-11). Two made at once on two
  threads loaded and unloaded the graphics drivers under each other, and the Vulkan loader jumped
  into one that was gone. Looking for OpenGL too had hidden it; it is now made once, kept, and
  `GpuFrames::new` opens it once instead of three times.

- **`App::with_app_id`: the name a Linux desktop knows the program by** (2026-12-11). Wayland takes
  no icon from a window — it looks for the `.desktop` file named as the window's `app_id`, and the
  engine set none, so every program's window had the desktop's stand-in icon and was not grouped
  under its launcher. The same name is X11's `WM_CLASS`; elsewhere it is ignored.

- **A whole game can be a script.** `entity::look_at(id, x, y, z)` turns an entity's front, `−Z`,
  at a point — where a camera looks and a light shines; its rule is held to the renderer's
  `Camera::looking_at` by a test. `camera::add(id)` makes an entity the camera the frame is drawn
  from (every other camera stops being primary), `light::sun(id, r, g, b, intensity)` the scene's
  sun, and `ui::text(id, words, size, x, y[, dx, dy])` puts a text on the screen, pinned to a point
  of the window, in the default font; `ui::set_text(id, words)` changes it. Five new
  `ScriptCommand`s: `LookAt` (applied by the scripting crate), `AddCamera`, `AddSun`, `ShowText` and
  `SetText` (answered by the facade's `PlayLoop`).
- **Geometry made in code can share its corners** (`MeshData::with_indices`). A `MeshData` was a flat
  triangle list, three vertices a triangle; one made with `changing`, uploaded as it is, then packed
  and sent every vertex of a smooth surface six times over. With indices each is held, packed and
  uploaded once, in 16-bit indices where they fit, on every target (`Mesh::new_indexed`'s welding is
  native only). Measured in gizmol, a molecular viewer, 1280×800 on an RTX 3050 laptop, the frame in
  which a surface of ~500 000 triangles arrives: hemoglobin 99 → 31 ms, GroEL–GroES 410 → 95 ms. The
  picture is the flat list's to the byte. `MeshData::triangle_list` gives the triangles flat whichever way
  they are held, `indices` and `is_empty` say which, and a scene saves the indices. `vertices()` is the
  triangle list only of a mesh without indices; nothing in the engine makes one with.
- **A script reads the fingers and the window.** `input::touches()` is every finger on the screen —
  its id, where it is, where it landed, whether it landed or lifted this frame — and
  `ui::window_size()` the window's width and height, in the same pixels.
- **`yilan` in the browser** (`demo-web/?oyun=yilan`): the first script the web build plays. The
  game moved to the shared `games` crate, so the desktop binary and the page run the same one. On a
  phone a swipe turns the snake, without waiting for the finger to lift, and a tap restarts; in a
  narrow window the camera steps back until the board fits. Its `--test` plays both. Rhai adds
  0.96 MB to the page's compressed wasm (6.84 → 7.81 MB). The frame rate is written in its top
  right corner, twice a second, averaged. It switches off the effects its scene shows nothing for —
  volumetric light, bloom, SSAO — and takes SMAA in TAA's place: 4.5 ms of GPU a frame is 1.3 at
  1080p (RTX 3050 laptop), the picture all but the same. **Y**, or a tap, hands the snake to an AI,
  at any moment; a turn takes it back. It knows a closed tour of the board and leaves it for a
  shorter way to the food only where it can come back to it, so it fills the board — all 253 foods,
  which the game now counts as won. The food used to fall on only 8 of the 256 cells, chosen by the
  low bits of a linear congruential generator; it falls on any free one.
- **`Time::measured_dt()`** — how long the frame really took, capped by nothing, which a loop says
  with `Time::set_measured_dt`. Never advance a game by it.

- **`Material::single_layer`: a see-through object that does not show its own far side.** A blended
  mesh is drawn in the order of its triangles, so a closed or folded one is painted over itself at
  random: a ghosted building shows some of its back walls through its front ones, a molecule's
  surface is a fog of its own folds. With `with_single_layer(true)` its depth is drawn first and its
  colour then only where it is nearest, so what stands behind or inside it shows through one layer of
  it. Back faces count only if the material is double-sided. For a lit (`Pbr`) material that blends by
  alpha; the depth stays, as glass's does. Two draws of the mesh in the place of one, in the same
  pass, and nothing for any other material. In the inspector as *Single Layer*, and saved.

- **`MeshData::prepared`: a large mesh no longer holds the frame that brings it.** Whatever uploads a
  `MeshData` packed its vertices, worked out its bounds and wrote the CPU's copy of its triangles on
  the thread that draws, in one frame, even where the mesh itself had been made on another. Called at
  the end of making one, `prepared()` does that there, with the welding, the closedness test and the
  LOD of a mesh that stays; copying into buffers is what is left to the frame. A molecule's surface
  of 810 000 vertices and a million triangles: that frame went from 206–317 ms to 40–67 (RTX 3050
  laptop, busy). The mesh is the same either way: both go through one piece of code.

### Changed

- **`MeshInstances::instances` gives a `Cow`** (2026-12-11), not a slice: a compact set's copies are made
  full ones for it. `compact_instances` gives those as they are kept. Where a `&[MeshInstance]` was
  wanted, `&set.instances()` is one.
- **A `MeshInstances` set that changes every frame costs less** (2026-12-11). Its instances were
  put in spatial order for the shadow maps whether or not a frame drew one; now only where something
  casts, and what is worked out of each copy is shared among the threads. A molecule of 95 000 atoms
  played as balls and sticks, 175 000 copies replaced every frame and no shadows: 50 ms a frame
  before, 38 now. Where nothing casts, a blended material's copies are drawn in the set's own order,
  as its documentation says.
- `yilan` is a script through and through: its board, sun, camera and HUD are built by
  `yilan.rhai`, and the Rust side loads the script and runs the play loop. Its `--test` checks the
  scene the script built, and that every segment is drawable.

### Fixed

- **A mesh or an instance set past 256 MB ended the program.** The native device asked for WebGPU's
  default buffer sizes: 1.5 million copies of a `MeshInstances`, or some four million vertices, and
  the next was a validation error. It asks for the adapter's own now, 4 GB on an RTX 3050.

- **An entity a script made was never drawn.** `entity::set_mesh` and `entity::set_color` gave it a
  mesh and a `MaterialDesc`, but the `MeshRenderer` the draw reads comes from the asset loader only
  beside a material it builds from a `MaterialSource` — a description's material is built
  elsewhere and gets none. Measured on `yilan`, whose snake and food were invisible while its
  `--test` counted the mesh and the colour; `kirici`'s bricks, paddle and ball, made the same way,
  had the same gap. The colour now brings a `MeshRenderer` when the entity has none.

- **`Time::fps()` tells the truth under 20.** The windowed loop caps a frame at 50 ms before it gives
  it to `Time`, so the frame rate, one over that, never read below 20 however slow the game ran —
  nor did a script's `time::fps()`, which went by the same capped `dt`. Both read the measured time
  now. What the game is stepped by, and `raw_dt`, which interface animation runs on, are unchanged.

- **A debug build no longer stops at a static body whose `Transform` field was written directly.**
  The physics bridge leaves alone the bodies nothing marked changed, and debug builds check that
  what it left alone equals the physics world's copy. They compared the whole `Transform`, with
  `local_matrix` — a cache the transform sync refreshes without a change mark — so `t.scale = …` on
  a static or sleeping body, without `update_local_matrix`, panicked on a later step ("left out of
  the sync differs from the physics world's copy"). `pinbol --test` did in debug. The checks compare
  position, rotation and scale now; a body moved without a mark is still caught. Release builds
  never ran the check, and nothing they simulate changed.

- **The forward-only path crashed in the driver when a process ended early.** It builds its lit
  pipelines again on a thread of its own when a scene brings a first light or shadow, and nothing
  waited for that thread: a process that ended meanwhile crashed inside NVIDIA's driver (SIGSEGV or
  SIGABRT), a test run after all its tests had passed. A renderer dropped now waits for the build it
  started. Not on Android, where the process outlives its activity. The desktop's own path builds
  nothing on a thread and never had it.
- **On a phone a reflection probe kept a room without its lights.** A probe is captured once, on the
  first frame it exists, and there the lit pipelines for the scene's lights were still being built on
  their thread: mirrors, clear coats and metals reflected an unlit room from then on. A probe captured
  while they are built is captured once more when they are in. In the browser, which builds them at
  once, and on the desktop nothing changes.
- **A scene saves a `MeshInstances` set**, as its list of copies, each copy's transform and colour.
  `0.13.0` left it out of scene files, so a set was gone after a save and reopen, or after the
  editor's ⏹ for an entity play had destroyed; the scene-fidelity test, which holds every
  component to being saved or saying why not, caught it.

## [0.13.0] — 2026-12-10

Two things since `0.12.0`, the same day: scripting that runs everywhere the engine does, and a mesh
drawn as many copies in one draw. The MSRV is unchanged (**1.96**). The minor moves because the
scripting language did: read **Changed** and **Removed** before upgrading.

Scripting is [Rhai](https://rhai.rs) now, and Lua is gone. `mlua` built a C Lua with a C compiler,
so `gizmo-scripting` could not build for the browser at all and carried an `unsafe impl Sync` for
its VM. Rhai is pure Rust: scripts run on the desktop, in the browser and on Android alike, and the
crate forbids `unsafe`. Every script must be rewritten — there is no Lua compatibility layer.

### Added

- **`MeshInstances`: one entity drawn as many copies, in one draw.** On an entity with a mesh, a
  material and a `MeshRenderer`, a list of copies (`MeshInstance`), each a transform, after the
  entity's, and a colour, times the material's albedo. The renderer walks the entity once, uploads
  the list into a buffer of its own only when it, the mesh, the material, the renderer or the
  transform changed, and draws it in every pass the entity's routing reaches — depth, G-buffer,
  forward, shadows. The list is an `Arc`: the render world shares it, never copies it. A molecule
  viewer's 59,000-atom protein, an entity per ball and half-bond, opened in ~20 s and drew a frame
  in 70–340 ms, all of it the renderer's work per entity; as two sets it opens in under 2 s, and a
  frame costs the GPU's triangles. What a set gives up is on the component: it is culled as a
  whole, its blended copies are not sorted, its copies have no motion of their own (TAA sees the
  camera's), it draws at full detail only, and it is never a backdrop, sky or mirror.

### Changed

- **Scripts are `.rhai` files.** The top level runs once when a script loads: its `const`s are
  constants every function reads, its `let`s are the script's state, on `this` in every hook and
  in every helper called as `this.helper()`. The hooks are the same three — `on_update(ctx)`
  (`ctx.dt`, `ctx.elapsed`), `on_init(id, props)`, `on_entity_update(id, dt, props)` — and a hook
  may take fewer parameters.
- **The API lives in modules: `entity::set_position(..)`, not `entity.set_position(..)`.** Vectors
  are `vec3(x, y, z)` values with operators and methods; the `entity::` and `ai::` calls that take
  `x, y, z` also take one `vec3`. Lists are 0-based Rhai arrays, records Rhai maps.
- **`entity.spawn` is `entity::create`, `entity.spawn_prefab` is `entity::create_prefab`** — Rhai
  reserves `spawn`. Both return the new entity's id at once, in every hook.
- **`ScriptEngine::new()` cannot fail** and returns the engine, not a `Result`.
- **`init_entity` and `update_entity` take the `&World`**, as `init_entity_in` and
  `update_entity_in` did; the world-less forms are gone.
- **The limits are Rhai's:** an operation budget per call
  (`ScriptEngine::DEFAULT_OPERATION_BUDGET`, `set_operation_budget`) and size limits on strings,
  arrays and maps (`MAX_STRING_BYTES`, `MAX_ARRAY_LEN`, `MAX_MAP_LEN`). The call depth and
  expression depth are pinned (`MAX_CALL_LEVELS`, `MAX_EXPR_DEPTH`, `MAX_FUNCTION_EXPR_DEPTH`):
  Rhai's own defaults are lower in a debug build, and two of the demos' scripts loaded in release
  and failed in debug.
- **Scripting builds for `wasm32` and Android.** `gizmo-app` and `gizmo-editor` list
  `gizmo-scripting` on every target, so a scene loaded in the browser keeps its `Script`
  components and the editor's script inspector exists there; CI's `wasm` job builds and lints
  `gizmo-scripting` and the facade with `scripting`.
- The five demo scripts (`bekci`, `mucevher`, `hirsiz`, `kirici`, `yilan`) are rewritten in Rhai and
  play the same: `bekci --test` and `kirici --test` pass at 30, 60 and 144 fps, `yilan --test`
  scores 17 with its 20 segments, as before.

### Removed

- **`mlua` and every Lua script.** `ScriptEngine::set_instruction_budget`, `set_memory_limit`,
  `DEFAULT_INSTRUCTION_BUDGET` and `DEFAULT_MEMORY_LIMIT` with it: Rhai counts operations and
  limits sizes instead of watching an allocator.
- `ScriptEngine::init_entity_in` and `update_entity_in` (see **Changed**).
- `ScriptCommand::SpawnEntity` and `SpawnPrefab`: a script's spawn always reserves the id, so it
  is always `SpawnReserved`.
- The public `api_*` modules of `gizmo-scripting`; what a script calls is documented on the crate.
- The wasm stub of the editor's `draw_script_section`, and every `cfg(not(target_arch = "wasm32"))`
  that kept scripting off the web.

### Fixed

- **A constant read in a helper.** Rhai's functions see nothing of the script's top level, so
  `const SPEED = 4.0;` read inside a helper is "variable not found". The engine's variable
  resolver answers it from the running script's constants, and only when the function has no
  name of its own by that spelling: a parameter called like a constant is the parameter. Compiling
  the script against its constants was tried first and dropped — Rhai's optimiser then wrote an
  array constant over a parameter of the same name, and left an array read through a method
  (`HATLAR.len()`) unresolved. Tested: `every_kind_of_constant_reaches_the_helpers`.

## [0.12.0] — 2026-12-10

Five weeks and 734 commits since `0.11.0`. Most of it came from games again, and from one above all:
Aevum, a real-time strategy game played on the desktop, in the browser and on an Android phone —
the strategy layer, the styled UI and text, the browser's files and the phone's screen below are
what it asked for. The MSRV is unchanged (**1.96**). The minor moves because public signatures did,
the ECS's queries most of all: read the **Changed** and **Removed** sections before upgrading.

What arrived, in short:

- **ECS:** `Query` has Bevy's shape — `for x in &q`, a filter as its second parameter, `&mut T` for a
  writable term, `Entity` as a term and `Query::get` taking one; `Parent` and `Children` hold
  `Entity`; `World::run_system`.
- **Strategy games:** the `gizmo-rts` crate and `gizmo::rts` — selection, control groups, orders and
  building placement, with a mouse or with fingers; a fog of war and a minimap.
- **UI (`gizmo-ui`):** styled boxes — each corner and side its own, angled and radial gradients,
  frosted glass, shadows, clipping — blended in display space as a browser composites a page; text
  fields that scroll, use the clipboard and edit as a browser's do; a classic scrollbar; labels
  that size their boxes; logical pixels (`DisplayScale`) and the `SafeArea`.
- **Text:** shaping and bidi, lines that break where each script allows, several sizes, faces and
  colours in one text, vertical text, `letter-spacing` and `line-height`, a text's gradient and
  shadows, `Text::max_lines`.
- **Rendering:** rain — falling, splashing, rippling the water, beading on or shed by a surface,
  dry under cover; a lens flare with anamorphic streaks; local exposure; screen-space reflections
  that are glossy, reach far down a street and cost a third less; planar reflections; occlusion
  culling; a mip-chain bloom; textures a game writes while it runs and `TexturePool`; vertices
  packed to 60 bytes from 104; a renderer that starts in half the time; a render budget and a
  frame-rate cap (`FrameLimit`).
- **Physics:** the substep rate is a choice, and at any of them bodies land, joints hold and nothing
  tunnels; big piles solved on every thread, an island's blocks four at a time with SIMD; cloth and
  soft bodies four times faster, bit for bit; soft bodies you can drop, stand and stack;
  `ExternalForce`.
- **Browser and Android:** asset files read the same on the desktop and in the browser
  (`gizmo::core::vfs`), a game's own files in IndexedDB; the browser and the phone draw the
  volumetric light, decals, the GPU particles and the fluid; the games as an installable Android
  app that fills the screen and survives the screen going off.
- **Audio, assets, editor:** buses that sum their sounds, carry a reverb and send to each other;
  glTF compressed by gltfpack or gltf-transform; assets renamed and moved with their identity.
- **Games:** thirty-nine new games and scenarios, `sabir`, `bilardo`, `zar` and `ray` among them;
  70 demos play themselves headlessly (`--test`) where 9 did in `0.11.0`, and
  `scripts/game-tests.py` makes them a gate.

Not everything that arrived has an entry of its own below: navigation on water (`Travel`), fleets
riding a swell (`Afloat`, `Swell`), rails (`RailNetwork`), what each player sees (`SightGrid`),
armies drawn as crowds (`CrowdAnimation`) and a frame timed on the GPU with no window
(`GpuFrames`) are described in `docs/STATUS.md` and their crates' docs.

### Fixed

- **An image several glTF files embed is one texture.** Every file's images were uploaded as its own, so a
  game whose pipeline embeds its palette atlas in each model (Sovereignty: one 1024² atlas, 5.6 MB on the GPU
  with its mips) paid for it once per model file loaded — hundreds of MB over a match, on a phone too. The
  asset manager now keys a glTF image by its pixels (a 128-bit hash of them as RGBA8), its size and the colour
  space it is read in, and a file embedding one already loaded gets that texture
  (`AssetManager::gltf_texture_count` says how many there are). In Sovereignty's bench, 10 of its 11 model
  files shared the first one's atlas.

- **The strategy overlays sit on their units when the interface is scaled.** `rts_overlays` put a health bar
  and the dragged box at window pixels straight into `Val::Px`, which the UI takes as layout pixels and
  multiplies by the `UiScale` on the display's density: right on a desktop, where that is 1, and off by it
  elsewhere — on a phone a bar stood 7 % right of and above its soldier. They go in layout pixels now,
  through `gizmo_ui::window_px_per_layout_px`, which a game placing a node at the pointer or at a unit uses
  too.

- **A phone no longer holds its frame while the lit pipelines are built again.** The forward-only path builds
  them for what a scene has (a sun's shadow, kinds of light, rain, decals, probes) and built them again in the
  frame when that changed, through the hot reload's `rebuild_pipelines`, which builds everything: on an Adreno
  618 that was 11 s when Sovereignty started a match and its sun came in, and Android ended the app (ANR,
  "waited 8001ms for MotionEvent"). A change now builds only the lit pipelines, on a thread of their own
  (`rebuild_forward_pipelines`), the frames drawing with the ones they have until `poll_forward_pipelines`
  puts the new ones in (5.6 s later on that phone, the game answering meanwhile). The browser still builds at
  once.

- **Crowd characters stand on an Adreno phone.** The baked poses were an `array<mat4x4<f32>>` in a storage
  buffer, and an Adreno 618 (driver V@0502) read it wrongly: every crowd character (Sovereignty's villagers)
  was drawn flattened across the ground, where SwiftShader and the desktop drew it standing. Every shader
  reads them as four `vec4` columns now (the same bytes); a test fails a phone's shader that holds a
  matrix in a storage buffer.

- **A mounted GLB imports.** `gltf_compat::import` read the file through `vfs` to look for compression,
  and a file without any went back to the disk (`gltf::import(path)`), where a mounted one is not: every
  model in an APK's pack, and in the browser's, failed with "glTF import failed" (Sovereignty on Android drew
  its HUD over an empty map). It imports from the bytes already read; only a file naming buffers or images
  beside it goes to its folder.
- **An Android app's log reaches logcat.** `App::run` installed the console subscriber on Android too, whose
  stderr goes nowhere there; every event after `run` was lost, though the hosts' `tracing` `log` feature and
  `android_logger` were set up to carry them. It is not installed on Android.

- **A frosted UI box fades once, and is gone at opacity 0.** Its fill came from the box list, already faded by
  the node's opacity, and the shader faded it again (a frosted panel at half opacity read 204 over white where
  a page reads 153); at opacity 0 its border, never faded on that path, was drawn at full strength with the
  glass under it (Aevum's selection panel, hidden by fading, left its frame on the screen). The frosted path
  takes the node's own `BackgroundColor` now, and a frosted box faded right out is not drawn.

### Changed

- **Each corner and each side of a UI box its own** — CSS's `border-radius: 0 0 8px 8px` and `border-top: 0`.
  `BorderRadius` is four corners now (`BorderRadius::all(r)`, `BorderRadius::new(tl, tr, br, bl)`; a scene's
  single number still reads, and corners alike are still written as one) and `Node::border` is the four
  widths (left, top, right, bottom) where it was the top one; the box's inner edge is the box less each
  side, its corners rounded by what is left of the outer ones. `TextRenderer::queue_box` / `queue_box_over`
  take the widths and radii as `Vec4`s, `queue_shadow` the radii; a glyph instance is 160 bytes.
- **taffy 0.13 → 0.16.** In 0.13 a grid with an `fr` or `auto` column gave an item whose height comes from its
  children nothing for its row: a label column (an icon over a name) beside an `fr` column was laid out at the
  height of the other cells, or at 0 alone (Aevum's tech tree: its empty category rows 5 px short). 0.14 fixed
  it. The conversion follows 0.16: unset alignments are taffy's `normal`, min/max sizes take `auto`, the measure
  goes through `compute_leaf_layout`; every node stays `relative` (0.16's default is `static`, no containing
  block for absolute children), and an absolute root is placed by its insets once (0.16 also moves it).

### Added

- **A strategy game played with fingers** (`gizmo_rts::touch`, `RtsController`, `gizmo::rts::RtsTouch`). A finger
  has no second button, so the rules read it by distance and time: a tap on one of the player's units selects
  it (twice, its kind on screen); a tap on anything else orders the selection there when it holds units, and
  selects otherwise; a finger held 0.3 s and lifted selects what is under it or nothing, held and dragged boxes;
  moved at once it drags the view and two pinch it (`RtsFrame::touch` carries the drag and the pinch for the
  game's camera). A building being placed follows the finger and stays where it was left
  (`Placing::held`, the ghost drawn there) for a confirm button to put down (`RtsTouch::confirm`); a road or a
  wall is drawn by a drag and laid by the same button. Once a finger touches the screen the rules are these,
  until a mouse button is pressed with none down. A touch that comes down on the interface is the interface's: a drag
  on the minimap or a button pans nothing. `TouchGestures` is pure and tested frame by frame; the
  facade's test drives it through `Input::on_touch`.

- **`gizmo::app::android::mount_pack`** mounts a `vfs` pack the APK carries in its `assets/`: a game whose
  files are not compiled in (Sovereignty: its data and 77 MB of models) reads them on a phone at the paths it
  uses on the desktop, as the browser's fetched pack lets it there.

- **Game data that reloads while the game runs: `gizmo::app::hot_data::HotData<T>`.** It holds a set
  of files and the game's own loader, and runs the loader again when the files change — the engine
  does not know the format. A loader error leaves the last good value and keeps the message for the
  game to show; a change is read only after the files hold still for two polls, so a half-written save
  is never read. Changes are found by polling length and modification time (0.25 s by default), which
  also sees editors that save through a temporary file. `poll_resource::<T>` polls it as a resource,
  logs, and sends `DataReloaded<T>`. New demo `canli_veri`, whose `--test` changes, breaks and fixes a
  file. Tests: `a_change_reloads_once_it_holds_still`, `a_bad_file_keeps_the_last_good_value_until_fixed`,
  `a_file_still_being_written_is_not_read`, `a_resource_reload_is_sent_as_an_event`.
- **A strategy game's skeleton: the `gizmo-rts` crate and `gizmo::rts`.** Selecting (a click, a dragged box,
  Shift to add or toggle, a double click for every unit of that kind on screen), control groups (Ctrl + digit
  stores, the digit recalls, a second tap reports a double tap), orders and building placement on a grid of
  free and taken cells, whose footprints snap to whole cells. The crate is the rules alone over `gizmo-math`
  and `gizmo-core` — a function of the frame's input and what is on screen, Stage A, tested without a window —
  and orders stay intentions: a right click is an `OrderKind::Smart` order at a target, and the game decides
  whether that means gather, attack or walk. The facade's `gizmo::rts` (`render`, `physics`, `ui`) feeds it
  from `Input` and the camera (`rts_frame`, which returns the frame's orders and placement) and draws a ring
  under each selected entity, `HealthBar`s, the dragged box and a green or red placement ghost
  (`rts_overlays`). `komutan` now runs on it, and its `--test` drags a real box with the mouse and orders the
  company with a right click. Tests: 16 in `gizmo-rts`, `a_box_selects_the_units_under_it_and_a_right_click_orders_them`,
  `a_despawned_unit_leaves_the_selection_and_its_groups`.
- **Fixed: `every_component_is_saved_or_says_why_not` was red** since the UI's new look (2026-11-27/28):
  `BackdropBlur`, `BackgroundGradient`, `BorderColor`, `BorderRadius`, `BorderStyle`, `BoxShadow`,
  `ContentSize`, `Outline` and `UiCursor` were all serde and none registered, so a saved UI lost them.
  Registered, with the strategy-game components (`Selectable`, `HealthBar`, `RingColour`). Test:
  `a_units_rts_components_round_trip_through_a_scene`.
- **Fixed: the facade's feature powerset was red** since `FrameLimit`: with `window` but not `render`
  `gizmo-app` has no windowed loop, and `frame_limit::next_frame_at`, which only that loop calls, was
  dead code under `-D warnings`. It is compiled with the loop now (and for its test).
- **Asset files read the same on the desktop and in the browser: `gizmo::core::vfs`.** `read`, `exists`, `list`
  and `read_to_string` answer from what is mounted (`mount_pack`, `mount_file`), and on the desktop from the
  file system after it. A game's `assets/` folder becomes one pack for the browser (`vfs::write_pack`), which
  the page fetches and mounts before the game starts (`gizmo::app::web::mount_pack_from("assets.pak")`). The
  engine's path-taking loaders — fonts, sprite images and atlases, glTF and its buffers, texture files (also
  the browser's async texture fetch), sounds — read through it, so a path that works on the desktop works in
  the browser, and a texture a game makes at run time can be mounted and named by path instead of written to
  a temporary directory. Test: `a_pack_round_trips_and_answers_reads`.
- **Fixed: `AudioManager::seek` froze a browser tab.** rodio's `Player::try_seek` hands the move to the audio
  thread and blocks until it is made; in the browser that thread is the page's own (and runs not at all before
  a click lets the AudioContext start), so a game seeking its music on its first frame never drew one. A seek
  now starts the sound again from the decoder sought to that point, on the same id with its route, fade,
  volume, pitch and pause, and `position` counts from there — no wait on any platform. Test:
  `a_seek_returns_while_nothing_pulls_the_mix_and_plays_from_there`.
- **A frame-rate cap and vsync a game sets: `gizmo::app::FrameLimit { max_fps, vsync }`.** A resource the
  windowed loop reads every frame — a settings menu changes it while the game runs. The cap holds the next
  frame's start `1 / max_fps` after this one's (the loop waits instead of drawing; in the browser it lets
  animation frames go); vsync switches the present mode. Test: `the_cap_holds_the_next_frame_after_the_last_ones_start`.
- **Fixed: `key_convention` was red** since the text-field commit added `home` and `end` to gizmo-core's key
  table without adding them to the test that checks every row against winit.
- **A game's render budget: `Renderer::set_render_budget(Option<pixels>)`.** The browser and Android start with
  one (640 × 360 and 1280 × 720 worth of pixels), which blurred a UI's text and small icons; a game raises it (or
  removes it) in its setup, and the app's first resize to the window's real size applies it. Test:
  `a_render_budget_caps_by_pixels_or_not_at_all`.
- **Fixed: a label's sized spans did not follow the UI scale.** A span's own size and its inline box were left
  as written while the rest of the label scaled, so a note made of sized spans drew at full size in a UI scaled
  to a third. Test: `ui_labels_follow_the_ui_scale`.
- **A game's own files in the browser: `vfs::write`, `vfs::remove`, `vfs::read_head`, and IndexedDB.** Saves,
  settings and logs written through `vfs` go to the file system on the desktop (atomically: `.tmp`, then renamed)
  and, in the browser, into memory and on to IndexedDB through a persistence hook (`vfs::set_persist`), which
  `gizmo::app::web::mount_user_files("<game>")` installs after loading what an earlier visit stored — reads stay
  synchronous. `read_head` reads a file's first bytes (a save's header) without the rest. Test:
  `a_games_own_file_is_written_read_and_removed`.
- **`WGPU_BACKEND` picks the desktop's graphics backend** (`vulkan`, `dx12`, `metal`, `gl`; wgpu's own variable,
  read through `Backends::from_env`; unset, every backend as before). Under Wine, whose shader compiler lacks
  Shader Model 5.1 resource arrays, DX12 cannot build the renderer and `WGPU_BACKEND=vulkan` can.
- **Fixed: an input replay recorded before key repeat existed no longer loaded** — `Input::keys_repeated`
  (2026-11-28) had no `#[serde(default)]`. Test: `a_replay_recorded_before_gamepads_still_loads`.
- **Fixed: the browser refused the lit and the text shaders** ("'textureSample' must only be called from
  uniform control flow", Chrome's Tint; naga accepts both). The lightmap is sampled at the top of `shade`, with
  the derivatives, instead of after the shadow loops and cut-outs (and sampled whatever its strength, chosen
  after); the glyph atlas before the branches on a vertex's mode. Without the first every forward pipeline of
  a page was invalid; without the second, no text or UI box drew.
- **Fixed: a UI box that lost all its children in one frame could panic the layout** ("invalid SlotMap key
  used", inside taffy's rounding pass) when one of them had been absolutely positioned. taffy 0.16 lays a
  childless node out as a leaf, and that path keeps the list of absolute descendants the node positioned
  before; the rounding pass then walked into removed nodes. `UiContext` now renews such a node as a fresh
  leaf in its place. Found by a game's main menu switching pages. Test:
  `a_box_that_loses_all_its_children_lays_out_again`.
- **Scrolled lists can have a browser's classic scrollbar.** `Scroll::with_bar(Scrollbar)` (the type a
  textarea's `scrollbar` already took, renamed from `FieldScrollbar`): while the content overflows, a strip
  `width` wide inside the right border that the content is laid out beside — narrower by it, as Chrome's
  `::-webkit-scrollbar` takes its room — with a thumb of its colour and corners, dragged along the padding box.
  It shows as `overflow: auto` decides: the layout runs without it, and again with it when the content
  overflows (kept when the narrower content then fits). Without one, the thin overlay is unchanged.
- **Angled UI gradients**: `BackgroundGradient::linear(deg, from, to)` — CSS's `linear-gradient(<angle>, …)`:
  0° upwards, 90° to the right; the gradient line through the box's centre as long as the box across it
  (`|w sin a| + |h cos a|`), so the corners it points from and to get the end colours and the others fall
  where Chrome puts them. GPU test: `an_angled_gradient_runs_corner_to_corner_as_css_does`.
- **Text fields scroll, and use the clipboard.** A field's text no longer spills out of its box: one line
  shows in its content box and scrolls across to keep the caret in view, a textarea shows in its padding box
  and scrolls down (to the caret's line, as Chrome: short of the last line's leading), the wheel scrolls it;
  `TextInput::scrollbar` (`Scrollbar`: `::-webkit-scrollbar`'s width and thumb) takes its strip while the
  text overflows, the text wrapping clear of it. ↑ ↓ move between a textarea's lines at the caret's x (the
  first line's ↑ to the start, the last's ↓ to the end). Ctrl+C / Ctrl+X / Ctrl+V go through the new
  `gizmo_core::window::Clipboard`, which the windowed loop installs on the desktop over `arboard` (X11,
  Wayland data-control, Windows, macOS); a paste into one line drops its breaks, a password is not copied.
  GPU test: `an_overflowing_textarea_scrolls_to_its_caret_and_draws_its_thumb`.
- **Text fields edit as a browser's do.** `TextInput` has a caret where the next character goes, drawn a UI
  pixel wide and blinking at Chrome's 500 ms (on its own real-time `TextCaretClock`, so a paused game's menu
  still blinks), and a selection drawn as Chrome draws one in a focused window: the glyphs white on rgb(1, 54,
  161), measured. ← → Home End move it (with Shift they select), Backspace and Delete take a character or the
  selection, Ctrl+A selects all, typing replaces the selection — each stepping again at the keyboard's own
  auto-repeat (`Input::on_key_repeated`, `is_key_just_pressed_or_repeated`; the windowed loop feeds winit's
  `repeat`). A press focuses the field and puts the caret at the character pressed on, a drag selects, Shift
  extends, a double press selects the word (`CaretHit`, installed over the renderer's fonts like the UI's text
  measure). `TextInput::multiline` is a `<textarea>` (Enter starts a line), `password` draws `•`s. The text
  layout gives where a caret stands (`FontLibrary::caret_stops`, `text_range_rects`, `text_caret_at`).
  `home` and `end` joined the key names. GPU test: `a_focused_text_field_draws_its_selection_and_caret`.
- **Textures a game writes while it runs** — three.js's `DataTexture` with `needsUpdate`: push a
  `material_sync::TextureWrite` (a name, a size, RGBA8) into the `TextureWrites` resource and a material that
  names the texture (`texture_source` or a map) draws its pixels, from code that has no renderer. Data, not
  colour: read as written, one level, sampled linearly and clamped. A write of the same size rewrites it in place;
  one of another size makes it again and rebuilds the materials over it (`Renderer::write_data_texture`). Found
  porting a strategy game whose water shader darkens itself by the fog-of-war grid. GPU test:
  `a_data_texture_the_game_writes_is_drawn_and_rewritten`.
- **`Text::max_lines`** — CSS's `-webkit-line-clamp`, and with one line `text-overflow: ellipsis`: past that many
  lines the text is cut, its last line shown filled with as much of the rest of its paragraph as fits before
  "…" (inside a word, as Chrome cuts it). Needs `max_width` to cut at.
- **Radial UI gradients**: `BackgroundGradient::radial(at, centre, edge)` — CSS's `radial-gradient(ellipse at x y,
  …)`: out from a point of the box to its farthest corner, in an ellipse of the box's shape (a menu's vignette).
  `TextRenderer::queue_box` / `queue_box_over` take a `GradientAxis` (vertical, horizontal, radial) in place of
  the `horizontal` flag. Every box gradient now mixes its colours premultiplied by their alpha, as a page does:
  opaque red fading to transparent blue is half-covering red half way (255, 128, 128 over white), not purple.
- **A UI node with only a gradient, a border or a shadow is drawn** when nothing else in the UI has a flat
  background or a label: the draw returned early, counting backgrounds and labels only.
- **`UiTransform::scale`** — CSS's `transform: scale(…)`: the node and everything in it grows or shrinks about
  its centre after layout (a child's scale on top of its parent's), hit-tested where it is drawn, nothing around
  it reflowing. The layout writes the scaled box, padding and border and the scale itself (`Node::scale`); the
  draw scales the node's text, corner radius, shadow and backdrop blur by it. `UiTween::scale` /
  `and_scale` animate it. A box's corner radius and shadow now also follow the `UiScale`, as its border did.
- **CSS's `letter-spacing` and `line-height`**: `Text::letter_spacing` adds room after every character (the
  last one too, as a browser's inline box keeps it; wrapping measures with it) and `Text::line_height` sets a
  line's height with the glyphs centred in it (half the leading above). `FontLibrary::layout_text` lays out a
  `Text` with all of it — lines or columns, runs, spacing — and is what the draw and the UI's content
  measure use.
- **A text's gradient and its shadows**: `Text::gradient` (`TextGradient::vertical(top, bottom)`, an optional
  stop between — CSS's `linear-gradient(180deg, …)` with `background-clip: text`) fills screen glyphs down the
  text's box, mixed in the display encoding; `Text::shadows` (`TextShadow::new(offset, blur, color)` — CSS's
  `text-shadow`, and a text's `drop-shadow`, the first on top) draws the glyphs again in the shadow's colour,
  moved, and blurred by a Gaussian of half the CSS radius: each layer's shadows that share a blur are drawn
  offscreen, blurred inside the box they cover and laid under that layer's glyphs (`ui_shadow`, over the blur
  the frosted boxes now share, `ui_blur`). A label scaled with the UI scales its shadows. Screen text only; a
  clipped text's shadow is cut before its blur.
- **A styled UI box is cut to the node that clips it** (`ClipContent`, a `Scroll` list): its corners, border,
  gradient, shadow and backdrop are kept and the box is cut where it is drawn (a clip rectangle on the box's
  instance, `TextRenderer::set_clip`), as glyphs and plain rects were already trimmed — a bordered row of a
  scrolled list was drawn whole, past the list's edge.
- **A UI box's gradient is mixed in the display encoding**, as a page mixes `linear-gradient`: half way from red
  to blue is 126, 0, 129, where it was 187, 0, 188 mixed in linear light.
- **Frosted UI boxes**: `gizmo_ui::BackdropBlur(px)` — CSS's `backdrop-filter: blur(…)`. Before the overlay the
  finished frame is copied out of the output and blurred (a separable Gaussian at half resolution, the largest
  deviation asked for this frame), and a box with a backdrop shows it under its fill, mixed as a page mixes it
  (display encoding); a frosted box fades as a whole with its opacity. The backdrop is what is drawn before the
  box — the scene, the UI layers under it and the backgrounds queued before it in its own layer (a dialog's
  veil, its parent): the overlay breaks its pass right before the first frosted box of each layer and blurs
  anew. An output that cannot be copied from (no `COPY_SRC`) draws
  the box as a plain one.
  `TextRenderer::queue_box_over` takes the blur and the opacity; `Renderer::record_overlay` now takes `&mut self`.
- **An unlit surface takes its vertex colour's alpha**, as three.js's `MeshBasicMaterial` with vertex colours
  does: `unlit.wgsl` read only the RGB, so a soft-edged glow pad built as a mesh (Aevum's selected building)
  came out a solid square. Black RGB still falls back to white, and no colour at all to opaque white.
- **The fog of war on the forward-only path** (the browser's and a phone's frame): its reduced composite never
  applied it — the desktop's composite did, from the depth — so a game's unseen ground was lit in the browser.
  The fog-of-war function and its two textures (the scene's depth, the cells) moved to `post_common.wgsl`, the
  forward-only composite binds them and applies it the same way.
- **The UI blends in display space, as a browser composites a page.** The overlay drew onto the sRGB output,
  so its alpha blending mixed linear light: half-transparent black over white read 188, where Chrome reads 128,
  and a glass panel ported from a web UI came out lighter over a bright scene (Aevum's selection panel over
  snow: 78 against the original's 55). The renderer now configures its outputs with their non-sRGB twin as an
  allowed view format (`Renderer::output_view_formats`, `GpuContext::output_view_formats`; the window's surface,
  a camera's `RenderTarget`, the editor's viewports, the test targets) and the overlay draws through that view
  with its encoding shader entry, so the UI's backgrounds, images and glyph edges mix the encoded values. Where
  the platform cannot view a texture in another format (GL, WebGL, Android's Vulkan surfaces) the old blend stays.
- **A UI node's image is drawn in its node's layer, and fades with it.** Every screen sprite was drawn once,
  over layer 0's backgrounds — so an icon on a button of a panel raised with `ZIndex` sat *under* that panel's
  own background (Aevum's top bar showed its buttons' icons through its glass), and a node faded with
  `UiTransform::opacity` kept its icon at full strength. `SpriteRenderer::set_overlay_layer` puts the screen
  sprites queued next in an overlay layer; the overlay draws each layer's backgrounds, its sprites, then its
  labels; `gizmo` puts a node's image in its node's layer and multiplies in the node's inherited opacity. A
  screen sprite on no node stays in layer 0.
- **UI labels size their boxes**: a `gizmo_ui` node with no children takes its `ContentSize` wherever its width or
  height is `Auto`, as CSS sizes a box to its text, and `gizmo` measures every UI node's `Text` into it — face,
  size, spans, columns and `max_width`, with the faces the renderer loaded — through a `ContentMeasure` hook that
  `ui_content_system` runs just before layout, so a label changed in this frame's update is laid out at its new
  size in this frame's draw. A row of an icon and a number is as wide as the number; a toast as tall as its lines.
  `FontLibrary` is cheap to clone (its faces shared) and `TextRenderer::shared_library` hands one out;
  `gizmo::systems::render::text_content_measure` builds the measure over any library, for a test without a GPU.
- **Styled UI boxes**: `gizmo_ui::BorderColor`, `BorderRadius`, `BackgroundGradient` and `BoxShadow` — CSS's
  `border-color` (as wide as `Style::border`, now on `Node::border`), `border-radius`, a vertical or
  horizontal `linear-gradient` (`BackgroundGradient::vertical` / `horizontal`) and an outer `box-shadow` — drawn as one antialiased rounded-rectangle SDF per box in the
  overlay's text pipeline, so their layering is the plain backgrounds' (ZIndex, then tree order). A panel ported
  from a web UI keeps its rounded corners, thin border and soft shadow.
- **Fog of war** (`gizmo_renderer::fog_of_war::FogOfWar`, a world resource): a grid of how much of the
  ground a player sees, one byte a cell over a rectangle of the XZ plane. The desktop's composite finds
  every pixel's ground position from the depth buffer and multiplies its display-encoded colour by
  `mix(floor, 1, sight)` — terrain, units and buildings alike, with no material changed — easing to full
  sight past the grid's edge and optionally hazing the scenery out there. A game ported from three.js gets
  the shade its patched `gl_FragColor` had. The forward-only composite has no depth and does not draw it.
- **`TonemapCurve::AcesFitted`**: the ACES fit three.js draws as `ACESFilmicToneMapping` (Hill's matrices
  and RRT/ODT fit, its `exposure / 0.6` inside), measured against three's numbers on the GPU.
- **`Input::cursor_inside` and `Input::is_focused`**: whether the cursor is over the window (false until a
  position is first reported, and after `CursorLeft`) and whether the window has the keyboard focus. An
  RTS's edge scrolling no longer reads the unreported `(0, 0)` as the cursor in the corner.
- **A screen `Sprite` on a `gizmo-ui` node is the node's image, and images can be repainted at
  runtime.** Beside a `Node` a screen sprite fills the node's content box (as a `Text` there is
  placed in it) and is not drawn while the node is hidden — an icon on a button, a minimap, laid out
  with the rest of the UI; Bevy's `ImageNode`. `Renderer::update_sprite_rgba` writes new pixels into
  a loaded image (same size; its id, sampling and normal map stay), and a game's update, which has
  no renderer, pushes them through the `SpriteImageWrites` resource, applied by the frame's
  preparation. Found replacing a game's egui HUD with the engine's own UI. GPU test:
  `a_sprite_on_a_ui_node_fills_its_box_and_takes_new_pixels`.
- **glTF files compressed by gltfpack or gltf-transform load: `EXT_meshopt_compression` and
  `KHR_mesh_quantization`.** Both tools write them by default, and the `gltf` crate refuses a file
  that requires them, so such a model did not load at all — found porting a game whose every
  building and tree is one. The loader now rewrites such a file into a plain GLB before importing
  it (`asset::loaders::gltf_compat::normalize`, public, bytes in and bytes out): every compressed
  buffer view decoded, every quantized `POSITION`/`NORMAL`/`TANGENT`/`TEXCOORD_n` widened to floats
  (min/max too), all buffers merged and a `.gltf`'s external images moved in. A file that requires
  neither loads as before. The decoders are meshoptimizer 0.25's in plain Rust
  (`asset::loaders::meshopt`: vertex codec v0 and v1, triangle and index-sequence codecs, the
  octahedral, quaternion, exponential and colour filters) — on every target, the browser's
  included, where the native-only `meshopt` crate the LOD code uses is not built. Checked against
  the reference library itself: `tools/meshopt-fixtures/gen.cpp` has meshoptimizer encode and decode
  126 vertex streams, 14 index streams and 7 filtered ones, and the Rust decoders give its bytes
  (`tests/meshopt_codec.rs`), with a gltfpack-shaped cube loading end to end.
- **`zar`, five dice thrown into a walled tray.** They tumble off each other and the walls, come to
  rest on a face and fall asleep; the faces up are the throw's score, and the next throw comes a
  second later (or on Space). `--test` throws sixty times: every die asleep within six seconds,
  inside the tray, and — unless it leans on a wall or another die, a cocked die, which is not
  counted — flat on a face, with the six faces' χ² under the 1 % line. Now 299 counted, χ² 1.7, the
  worst 0.0065 rad off flat, one cocked. Writing it found a die resting tilted on the floor (a body
  still being pushed out of a contact fell asleep, see Fixed).
- **A surface has textures of its own; a shader graph samples them.** `MaterialMaps::surface` names
  them, and they are one 2D array at binding 5 of the material group (`t_surface` in
  `gizmo::material`), a layer each, at the size of the largest, read as sRGB, mipmapped. A shader
  graph's are its own (`ShaderGraph::textures`, `add_texture`; a **Surface Texture** node samples one
  by index, and the Shader Graph tab lists them); resolving the graph writes them to the material.
  `MaterialBuilder::surface` binds an array built by hand. `dunya`'s terrain moved its five ground
  textures there from the map slots it had borrowed.

- **Buses sum their sounds, carry a reverb and send to each other.** Every bus is a node of its own —
  a mixer its sounds connect to — whose sum goes through its own reverb
  (`AudioManager::set_bus_reverb`) and on to the master. `Mixer::set_send(from, to, level)` copies a
  bus's output, after its fader and its effect, into another bus, where it is summed with that bus's
  sounds and comes out under its gain: a reverb return fed by the others
  (`Reverb::hall().with_dry(0.0)` — `Reverb::dry`, how much of the sound itself a reverb keeps, is
  new). The copy arrives a frame late and keeps its channels. A send that would close a loop, or a bus
  sending to itself, is refused (`SendError`); level `0` removes a send. `Mixer::sends`,
  `Mixer::send_level`, `AudioManager::bus_reverb`.

- **The editor renames and moves assets, and their identity goes with them.** The browser's tile
  menu renames (✏️; the extension, which is what the loader reads a file as, cannot change), and a
  tile dropped on a folder moves into it. `AssetManager::move_asset` moves the file or folder with
  its `.meta` sidecars and updates the registry, refusing to overwrite anything (`AssetError::Move*`).
  The studio then rewrites every component of the open world that names a moved file: meshes in
  each of their key forms, materials and their maps, terrain, particles, decals, cookies, fonts,
  sprites, tilemaps, glTF models, scripts and sounds. Scene files on disk need nothing, since their
  identities find the new path. Refused during ▶.
- **An asset renamed outside the editor keeps its identity** when the file did not change in the
  move. Sidecars record the file's length and FNV-1a (`AssetMeta::content`, `ContentId`). A scan
  gives a file with no sidecar the identity of the one orphaned sidecar that recorded its bytes
  (in memory only); an import moves that sidecar onto it. Before, the identity was orphaned and an
  import minted a new one. An import also records content in sidecars written before it, and keeps
  it current.

- **A rollback session checks its peer before it plays** (`RollbackSession::handshake`). Both
  peers must start from bit-identical worlds stepped alike, and nothing checked it: two peers with a
  different substep rate, gravity, solver setting or body mass, or with player ids that did not
  mirror, started together and drifted apart with nothing to say why. Each now sends a
  `NetworkPacket::Hello` — `ROLLBACK_PROTOCOL`, its player ids, and a hash of its world as it starts
  (`PhysicsWorld::state_hash`, the new `PhysicsWorld::settings_hash` over what decides how the world
  steps and a snapshot does not carry, and the tick length) — until the other answers it, and
  compares the other's with its own. `try_advance` holds until they agree; a mismatch is
  `Handshake::Refused` with its
  reason (`Mismatch::{Protocol, Players, World}`), and the session stops simulating.

- **`sarkac`, a pendulum wave.** Fifteen ball-socket pendulums on a static beam, the k-th long
  enough to swing 51 + k times a minute, released together, undamped. `--test` measures every
  period over thirty seconds against the analytic one (a compound pendulum at large amplitude)
  and every amplitude against the release angle: 0.002 % and 0.13 % now. It found the point
  constraint below.
- **`tahterevalli`, a seesaw that throws a ball.** The game:
  - a plank on a hinge (`Joint::hinge`) at the top of a static block, with a lip that holds the
    ball, a child collider of the plank;
  - a box dropped on the raised end throws the ball;
  - a round ends by teleporting the plank and the ball back (`Transform` and `Velocity` written)
    and despawning the box.

  `--test` plays two rounds. Each checks:
  - the rest's geometry: the plank's end on the ground at `asin(pivot / half length)`, 17.46°, and
    the ball in its corner within a centimetre;
  - a throw higher than a metre that takes no more energy than the dropped box gave up;
  - a hinge that opens at most 1.4 mm through the impact and stays in its plane;
  - the two rounds' throws equal within 2 cm (1.5 mm apart).

  It found that the plank and the ball never slept at rest, shaking at 5–6 cm/s: joints and
  contacts were solved in separate passes (fixed above). They sleep now, and the test requires it.
- **`domino`, thirty stones along a path that bends.** A straight, a quarter circle and a
  straight; stones 10 cm thick and 1 m tall, 0.5 m apart, standing asleep until a thrown ball
  tips the first. `--test` checks:
  - every stone stood and slept before the throw;
  - all thirty fell in order (the wave runs at 3.3 m/s, 1.05 √(g·h));
  - none left its place;
  - the pile came to rest asleep at the angle its geometry sets: two stones touch when their
    perpendicular gap is a thickness, `cos θ = thickness / spacing`, 78.5°, every stone within
    1.6° of it.

  Tried at 2 cm stones and at 0.8 and 0.95 m spacing too: the same, at 87.7°, 82.8° and 84.0°.
  It found nothing to fix.
- **`bilardo`, a billiards table at real scale.** A 2.54 × 1.27 m cloth, 28.6 mm balls of 170 g,
  cushions, and six pockets as triggers under the cloth's edge. It sets its own restitution
  threshold for its scale (`ConstraintSolver::restitution_velocity_threshold`). `--test` plays
  three shots:
  - a head-on shot: the object ball goes straight, within a millimetre;
  - a shot into a corner pocket;
  - the break: every ball on the cloth or potted, all still, none faster than the cue ball, and
    the table rolling for more than five seconds.

  It found the rolling friction fix above.

- **`inis`, a lunar lander.** A compound, breakable, planar lander, with a main engine and side
  thrusters (`ExternalForce`), lands on a pad under the moon's gravity. Its height comes from a ray
  that skips the lander itself. Controls go through `Input::move_axis`, so a stick throttles. An
  autopilot flies `--test`: a soft landing on the pad, and a hard fall onto rocks where it must
  break and its legs fall free. It found both fracture fixes above.

- **The fight HUD is the game's: `gizmo::systems::fight_hud`.** The two fighters' health bars and
  names, the round, its clock and the K.O., as UI nodes, built and kept in step by
  `fight_hud_system` while player 1 and player 2 are in the world and taken down when either is
  gone; `PlayLoop` runs it, in the editor's ▶ and in the exported runtime. The round is a resource,
  `FightRound` (round 1, 99 s, counting down while both stand), which a game that plays several
  rounds advances. It was painted by the editor's Game panel with egui, so an exported fight had no
  HUD. Covered by a unit test, a play-loop test of its layout, and a GPU test of its bars in the
  game's picture.

- **A component's `Entity` fields survive a scene** (`gizmo_core::entity::references`). The scene
  format spawns its entities again under new ids and remapped only `Parent`, `Children` and joint
  endpoints; a component holding an `Entity` — a target, a key, a squad — was written as a number
  and read back as the same number, naming whatever held that id in the new world. Inside the
  scopes a scene now opens, every `Entity` a component serializes, in any shape, is a reference:
  saved only if it names an entity being saved (else `Entity::INVALID`, a stale handle included),
  read back as what that entity became. Covered for a file, the editor's ▶ (`of_entities` →
  `instantiate`), a snapshot restore and a copy; outside a scope the wire form and behaviour are
  unchanged. `entity_references.rs` — each test is red without the scopes.
- **`SceneData::duplicate`: a copy within the same world**, the editor's `Ctrl+D`. A reference inside
  the copied subtree names the copy's own entity, one outside it the same entity as the original's.
  `Ctrl+D` was a round trip through a temporary prefab file, which named the original's own
  entities from the copy (a raw id); a file is for other worlds, so the round trip is gone, and with
  it the temporary file and its two failure messages.

- **Breaking things in a game says what broke: `BreakEvent`.** A `Breakable` that shatters sends
  one into `Events<BreakEvent>` (`world.init_events::<BreakEvent>()`): the body, where it stood, where
  it was struck, how many pieces, its `break_sound`. `fracture_step` and `explosion_step` return the
  same list. Nothing said it before — the body was despawned by the step that broke it.
- **Behaviour trees can be reactive (`BtNode::reactive_selector`, `reactive_sequence`).** A reactive
  selector asks its children again every tick and a higher one that runs aborts a lower running one;
  a reactive sequence checks the conditions before its running step every tick. Both composites
  carry `reactive: bool` (`#[serde(default)]`, so older trees read as the memory composites they were),
  and the editor's tree inspector has a checkbox for it. Found by `ari`: with a memory root no bee ever
  fled the hornet.
- **A script can set a collider's friction and restitution: `physics.set_material(id, f, e)`**
  (`ScriptCommand::SetColliderMaterial`). They left `add_rigidbody` for the collider and no Lua call
  took them over.
- **`SteeringWeights::arrive` does something**, with `slowing_radius`: an `arrive` term in
  `combined_steering`. It was read by nothing. Its default is now `0.0`, which is what every caller got.

- **`ViewOptions` for `draw_camera_into`: what an editor's view draws past the camera's picture.**
  This is the game path's side of drawing the studio's Scene panel through it, as its Game panel
  now is.
  - `with_hud()`: the frame's HUD, as the game draws it.
  - `with_furniture()`: the editor's `EditorOnly` objects, read by `collect_draw_items` as
    `Renderer::draws_editor_furniture`, which every other view leaves off. Mirrors captured for the
    view are the game's.
  - `with_shading(ViewShading::{Lit, Normals, Albedo, Wire})`: the toolbar's pictures.
    - Normals and Albedo are `Renderer::shading_mode` 1 and 2, as `deferred_lighting.wgsl` numbers
      them.
    - Wire is new, `Renderer::wire_only`: world geometry as lit lines only. Nothing goes into the
      G-buffer and the shaded forward draw is skipped; the sky, a backdrop and the grid keep their
      draw. The engine's wireframe so far drew lines over the shading.
    - Native only: the forward-only path has no line mode.
  - The view's settings are its own and are put back after it.
  - Tests: `editor_furniture_is_drawn_only_into_an_editors_view` and
    `a_wire_view_draws_edges_and_not_faces`. Removing the check, or the lines-only decision, fails
    each.
  - **Breaking:** `draw_camera_into`'s last parameter is the options, not `hud: bool`.

- **Anamorphic streaks, with the lens flare (`LensFlare::streak`, `streak_threshold`, `streak_length`,
  `streak_tint`).** The brightest lights are drawn out sideways across the frame, as an anamorphic lens draws
  them, tinted blue by its coatings.
  - Kawase's streak filter ("Frame Buffer Postprocessing Effects in DOUBLE-S.T.E.A.L", GDC 2003) runs over the
    flare's quarter-size source: four passes one way along X, four taps each, 1, 4, 16 and 64 texels apart.
    Every distance up to 255 texels is one choice of tap in each pass (its digits in base four), weighted by
    the attenuation to the power of the distance. So the passes are an exact exponential falloff, and
    normalised pass by pass they keep the light they spread.
  - Each way is drawn in turn, and each way's last pass adds to the flare. A first try with taps either side
    of each pass reached a distance more ways than one, and beaded the streak.
  - The streaks have a threshold of their own, above the ghosts' (3 by default), so the broad highlights that
    flare do not draw lines across the frame. They reach 0.12 of the frame's width by default.
  - None by default.
  - `the_anamorphic_streaks_draw_a_light_out_sideways`: light 80 texels either side and none above or below.
    The streak fades without a bead (taps either side read 45 texels brighter than their neighbours), and
    under its threshold there is none.

- **A lens flare, as Unreal's image-based one (`Renderer::lens_flare`, `post_process::LensFlare`).** A lens's
  elements reflect a bright light between them. The reflections land on the image as copies of it scaled and
  mirrored about its middle (the ghosts) and as a ring round the middle (the halo), each blurred by the aperture
  (after John Chapman's "Pseudo Lens Flare", 2013).
  - What flares is thresholded texel by texel on the bloom's first level, half the frame's size, so a lamp a few
    pixels across keeps its brightness: a quarter-size level spread it as thin as a lit window. It is then
    filtered down a chain of its own to a sixteenth (`fs_flare_extract`, then the bloom's down pass).
  - Eight ghosts with Unreal's `LensFlareTints` defaults, and a halo whose red and blue spread apart along its
    radius, are copies of that chain's last level (`fs_lens_flare`). The composite adds them with the bloom.
  - That level is read through a cubic B-spline: four bilinear taps weighted as its sixteen texels are. The
    flare is drawn at four times its size, and a bilinear tap magnified that much left the texels' squares and
    diamonds in every ghost; the spline leaves round ones.
  - `intensity`, `threshold`, `halo` and `chromatic`. None by default (intensity 0); the forward-only path has
    none.
  - `the_lens_flare_ghosts_a_light_through_the_middle_and_is_black_while_off` (in `gizmo-renderer`): a square's
    first ghost lands across the middle (39.4 there, 0.000 where none lands). Off, or under the threshold, the
    flare is black.
  - `the_lens_flare_reaches_the_frame_across_its_middle_from_the_light`: the composite adds it, 58.6 → 247.6
    round a bright cube's mirror point, and nothing while it is off.

- **The GPU timer marks the shadow maps and the screen-space reflections stage by stage.**
  - `gpu.shadow_maps` (the sun's cascades and the local lights' layers) now lies inside `gpu.shadows`, which
    keeps the rain map.
  - `gpu.seen`, `gpu.ssr_prepare`, `gpu.ssr_march`, `gpu.ssr_blur` and `gpu.ssr_apply` lie inside
    `gpu.surface_effects`, which keeps the SSGI.
  - A frame holds 256 marks, up from 64: past it a mark was dropped, and with it the time of what it closed,
    which every view's thirty-odd marks would soon have reached.
  - A wet drive in `nfsu2-gizmo`: the cascades 1.0 ms and the rain map 0.3 (the cars alone cast there), and
    the reflections' march 0.9 ms of their 1.9.

- **The frame's GPU timer marks the post-processing stage by stage.** `gpu.exposure` (auto and local
  exposure), `gpu.bloom` and `gpu.composite` now lie inside what `gpu.post` held whole. `gpu.post` keeps what
  follows: the edge filters and the overlay. `post_process::run_post_processing` is now `run_bloom`, then
  `run_composite`. A wet drive's 2.7 ms of post turned out to be 1.3 ms of bloom, 0.6 of exposure and 0.5 of
  composite.

- **The volumetric light marches at the resolution it is asked for, upsampled by depth
  (`VolumetricState::set_march_divisor`).** It marched at half the frame's resolution, filtered plainly onto it.
  Now the march's size is a setting (2, half, by default; `nfsu2-gizmo` asks for 4, a sixteenth of the pixels), and
  the apply pass upsamples by depth. Each pixel takes the march's four nearest texels, weighted as bilinear
  filtering would and by how near the surface each texel's ray stopped at (written in its alpha) stands to the
  pixel's own. So the air marched past a lamp post does not spill onto the post, however coarse the march. A
  drive down `nfsu2-gizmo`'s lamp-lit streets: haze 4.4 ms at 2 and 1.4 ms at 4 (1080p, AMD 780M).
  `a_coarse_march_keeps_a_lamps_halo_off_the_post_in_front_of_it`: a 12 cm post before a lamp's air reads 493.3
  marched at 4 against 498.2 with every pixel marched; filtered plainly, 571.9, brighter than the halo beside it.
- **The frame's GPU timer marks what blends part by part.** `gpu.veil`, `gpu.haze`, `gpu.transparent`,
  `gpu.motion`, `gpu.particles` and `gpu.rain` now lie inside what `gpu.blended` held whole. A drive's 7 ms of
  `gpu.blended` turned out to be 5.7 ms of haze.

- **Rain beads on a sealed surface (`rain_beads` in `surface.wgsl`).** On paint, glass and metal
  (`Material::porosity` 0) the rain stands in beads.
  - Laid out in the surface's own space, the model's coordinates, so they stay where they landed as a car drives:
    three grids of 12 mm cells, each holding a drop with the likelihood the wetness gives, the most on top, some on
    the sides, none underneath.
  - Where a surface slices a drop's sphere it shows a hemisphere, a bead with the steep sides water has on wax. Its
    slope is in closed form and tilts the normal through the positions' screen derivatives alone (Mikkelsen's
    surface gradient), with no tangent frame and the bead never differentiated.
  - Inside a bead the surface is water, widened by how much the bead's normal turns across the pixel,
    `(footprint / R)² / 4` — geometric specular anti-aliasing in closed form. Drawn as smooth, a bead a pixel wide
    caught a light as a square of glare.
  - Drawn down to about a pixel: fixed on its surface, a bead is a still detail TAA's jitter resolves. Faded past
    that, and not folded into the roughness, since a beaded surface reflects as a sharp lobe between the beads and a
    broad one off them, which one widened lobe would turn matt.
  - On a PBR surface, deferred and forward. The G-buffer's PBR route carries the model-space position in the vector
    the baked route uses for its ambient (`route_extra`, chosen by the instance's route): its fragment stage has no
    location left. The forward shader carries it in location 14, which only the phone path's per-vertex sun shadow
    takes, so there are no beads there, where one is under a pixel anyway.
  - Not on a baked-lit surface, the still, lit-ahead world, which takes the rain as a film, puddles and rings. On
    the baked paths the bead code cost a city's every pixel 0.68 ms of forward GPU time a frame, beading none of
    them: code a fragment never runs still holds the registers it would.
  - Measured with `nfsu2-gizmo`'s `nfs_city NFS_TIME` (1080p, wet, AMD 780M, the same view drawn 120 times, three
    runs each against the build before). A wide view of the city: no cost (forward −0.06 ms). From a chase camera:
    G-buffer +0.04 ms. A car's boot filling the screen: G-buffer +0.18 ms, forward −0.34, since its glass's film no
    longer ripples.

  `rain_beads_on_a_sealed_surface_and_the_beads_ride_with_it`, from the G-buffer:
  - from 40 cm, 1,130 texels tilt on a sealed wet slab, none on a porous or dry one;
  - moved 42 cm with the camera, 16,383 of 16,384 texels are the same (13,113 with the beads laid out in world
    space);
  - closer, the beads are smoother (median 0.443 from 15 cm, 0.733 from 40);
  - from 3 m none is drawn.

- **A sealed surface sheds the rain (`Material::porosity`).** Rain (`Renderer::wetness`) darkened everything
  that faced up by the same 0.6 and stood puddles on everything flat, so a car's paint went as dark as the road it
  drove on, and a puddle of the world's noise slid across its roof as it drove. Darkening is the pores', water
  filling them (Lagarde, "Water drop 2b", 2013). Now a material says how much of the rain soaks in:
  - 1, the default: asphalt, concrete, wood, cloth. As before: darkens, holds puddles.
  - 0: paint, glass, metal, plastic, rubber. Takes the water's film — as smooth as a soaked surface, rippled by
    the rain falling — and neither darkens nor holds a puddle.

  `with_porosity`, the scene file's `porosity` (a scene saved before it is porous, as it was drawn:
  `a_description_saved_before_porosity_reads_as_porous`), and `Material.porosity` for property animation. It rides
  `InstanceRaw::texture.y` as `1 −` itself, so zero bytes are the porous default, and reaches every path that wets
  a surface in a carrier it already had: the forward shader's flat integers (`inst_flat`, now three, in 255ths —
  its glass tier has no location left), the G-buffer's and the baked-lit shader's coat and cut-out vectors.
  `a_sealed_surface_sheds_the_rain_and_a_porous_one_soaks_it_up` (both paths: the porous floor at 0.843 of its dry
  light, the sealed at 0.995) and `a_sealed_surface_holds_no_puddle_and_keeps_its_colour` (G-buffer: 16,247
  texels of puddle porous, none sealed, which keeps the dry colour texel for texel and its film's 0.2); each fails
  with porosity taken out of the darkening or the puddles.

- **Rain falling ripples the water it falls on (`Rainfall::ripples`, `rain_ripples` in `surface.wgsl`).** While
  `Renderer::rainfall` falls, a puddle is no longer a still mirror: each drop that lands in it throws out a ring of
  small waves that spreads and dies, and a soaked surface's film ripples at 0.3 of that. Nothing is simulated.
  - The ground is four grids of 30 cm cells laid over each other; each cell takes a drop at a time and place of its
    own, so that `ripples` rings land per square metre per second (60 by default, at most 99, past which they
    saturate rather than cut a ring off mid-life).
  - A ring is a packet of 3 cm waves running out at 0.25 m/s for 0.45 s, fading as it goes. The fragment gets the
    water's slope, which tilts its normal on every path that wets a surface (forward, G-buffer, baked-lit, and the
    inputs a baked surface writes for the reflections — one `water_normal`, where each had its own copy).
  - Where a pixel spans more than a wavelength the rings are not drawn: their slopes would alias into sparkle.
    Their variance over the pixel goes into the roughness instead (Toksvig, 2005), in closed form within 7 % of the
    field's own, sampled. A far puddle's reflection blurs where a near one's shimmers.

  `rain_ripples_the_water_it_falls_on_and_still_water_is_a_mirror` reads the G-buffer back. Without rain falling,
  every texel of a puddle faces straight up. With it, seen from 60 cm, 925 of 16,384 texels tilt and the 12,593
  within 75 cm keep still water's roughness. Seen across 25 m and more, all 584 texels still face up and their
  roughness is 0.134. Drawing the rings however wide the pixel, 36 of those texels tilt; without the variance, none
  roughens. On `nfsu2-gizmo`'s wet night the G-buffer pass takes 0.7 ms with or without them (AMD 780M).

- **Rain falling and splashing (`Renderer::rainfall`, `gizmo_renderer::rain`).** What `Renderer::wetness` does to
  surfaces, this does to the air. Streaks fall round the camera: each drop is its instance index, a point of a box
  round the camera moved down with the clock, so nothing is simulated or uploaded. A drop is drawn along where it
  went relative to the camera while a shutter (`Rainfall::shutter`) was open: its fall, and the camera's own
  motion. At a car's speed that draws the near drops out into lines streaming past, as much dimmer as they are
  longer, because its light is spread along them. A drop within two metres of the lens is out of focus and fades.
  A drop is a few millimetres wide, drawn at least a pixel and a half wide with what it covers of that as its
  strength. It is lit by its cluster's lights, scattered forward the most, through a spot's cone and cookie: a
  street's rain shows in its lamps and below a low beam's cut-off, not in the dark between them. Splashes are
  crowns of water thrown up and falling back on the surface the rain map says the rain lands on, turned to the
  camera. A ring lying on the ground was under a pixel tall at 7 m seen from a car's height. A drop under cover is
  not drawn, and a splash lands on the roof, not under it
  (`rain_falls_and_splashes_in_the_open_and_not_under_a_roof`: 0 pixels changed under a carport's roof, 1333 and
  143 in the open; 1376 and 142 under it with the cover test taken out). The camera's velocity is each view's own,
  and nothing across a cut or a pause (`a_views_camera_velocity_is_its_own_and_nothing_across_a_cut_or_a_pause`).
  `nfsu2-gizmo`'s wet night, 20,000 drops: 0.4 ms of GPU on an AMD 780M.

- **Local exposure: each pixel exposed for its own neighbourhood (`Renderer::local_exposure`).** One exposure for the
  whole frame cannot hold a night street and a car's bumper lit by headlights five metres off: an exposure that keeps
  the street dark burns the bumper. What UE5 calls local exposure, in its bilateral-grid form
  (`crate::local_exposure`): the frame is sorted into a grid of 32-pixel cells by 24 bins of log2 luminance (a compute
  pass, workgroup atomics), blurred along x, y and the bins, and the composite reads each pixel's neighbourhood
  average among the pixels about as bright as it, pulls it towards a pivot by the contrast on its side and keeps the
  pixel's difference from it — `out = pivot + (b − pivot)·contrast + (l − b)·detail`, in log2 of the exposed
  luminance. Because the bumper is averaged with the bumper and not with the dark boot above it, compressing one does
  not darken the other: no halo. `LocalExposureSettings`: `highlight_contrast`, `shadow_contrast`, `pivot`, `detail`,
  `blur_cells`, `blur_bins`; the defaults change nothing. Off by default, as auto exposure is; while off the composite
  binds a neutral group 5 and the frame is bit-identical. Native only. Test
  `local_exposure_keeps_a_burning_patch_from_burning_and_leaves_the_dark_around_it`: a checkered panel thirty times
  over white in front of a dark wall — one exposure burns it (253–255), local exposure at ½ brings it down with its
  checker (237–253), the wall within two cells of it does not move a step (a grid read from the wrong bin moves it
  39), and every setting at 1 is the frame without it.

- **A light the bake does not hold lights a baked-lit surface: `in_bake` on every light.** A baked-lit surface
  (`Material::with_baked_lit`) took its light from its bake alone, so a car's headlights on a baked city street lit
  nothing on the road, and only its reflection reached it in the rain. Now each light says whether its direct light
  is already in the bake (`PointLight`, `SpotLight`, `RectLight` and a non-sun `DirectionalLight` gain `in_bake`
  and an `in_bake()` builder). A city's street lamps baked into its vertex colours are `true`: a dry baked surface
  takes nothing from them, and a wet one their reflection, as before. Every other light — `false`, the default, as
  the lightmap baker already has it — lights a baked-lit surface as it lights any surface, on every route the
  surface takes (`baked_lit.wgsl`, the G-buffer's baked branch, the forward-only path). **A scene whose lights are
  in its baked-lit surfaces' bake must now say so**, or they light those surfaces twice. The cost is kept off the
  dry city: the lights outside the bake lead the frame's light array (`collect_scene_lights`), so every cluster's
  list starts with them, and a baked-lit surface's loop stops at the first light past them —
  `SceneUniforms::unbaked_lights`, in what was padding. A double-sided baked-lit surface seen from behind is now lit
  on the side the camera sees in the forward shader too, as the G-buffer route lit it. Tests:
  `a_light_outside_the_bake_lights_a_baked_floor_and_one_inside_it_does_not` (a lamp the bake holds changes nothing
  on a dry floor, to the byte; a headlight further off lights a pool; with both, the frame is the headlight's —
  which fails if the order is the rank alone), `the_lights_outside_the_bake_lead_the_array`, and the route test now
  carries a headlight (the G-buffer's frame against the forward one). The inspector has an "In the bake" box.

- **TAA holds small bright lights steady under a moving camera.** In `nfsu2-gizmo`'s night city the lit windows,
  neon and signs blinked as the car drove with TAA on (its MOTOR-NOTLARI #27; the game had TAA off since). TAA
  clamped the history to the neighbourhood's colours and blended in linear light, where a light a pixel wide and
  many times brighter than the wall around it, which the jitter puts in one frame and leaves out of the next, swung
  the box from wall to light and back — a frame without the light took its history down with it. The resolve now
  clamps and blends each colour over one plus its brightness, and expands the result back (Karis 2014): a light
  weighs no more than a bright surface does. Test `taa_holds_small_bright_lights_steady_under_a_moving_camera`: a
  dark facade with sub-pixel windows thirty times brighter, the camera sliding past; over the bright pixels, how far
  they move from one frame to the next against how bright they are — 0.069 with the old resolve, more than the 0.054
  without TAA at all, and 0.015 now. (Clamping to the neighbourhood's mean and spread in YCoCg instead was measured
  too, and changed nothing that the weighting had not.)

- **A desktop game can take the deferred path away and draw forward.** `Renderer::deferred` is a public field, and a
  game that set it to `None` on the desktop failed validation at its next lit surface: the lit forward pipelines
  read the deferred path's irradiance group (group 5), which only the deferred path bound. And SSAO, the
  screen-space reflections and GI, decals, TAA and the volumetric light — each built from the G-buffer's targets,
  and none on the forward-only path — went on drawing from them and failed validation too. Now the lit pipelines
  read an empty irradiance volume in its place (`Renderer::irradiance_group`), and the frame drops the G-buffer's
  readers with it (`Renderer::keep_gbuffer_readers`), as the renderer builds them only beside it. Test
  `a_desktop_view_without_the_deferred_path_draws_lit_surfaces_forward`: a lit box on a lit floor under the sun,
  every effect at its default, draws both lit; binding nothing at group 5, or keeping the readers, fails it.

- **The rain on a baked-lit surface glints with the sun and the lamps.** A baked surface's light is the bake's, which
  holds no reflection of a lamp — a reflection depends on where it is seen from — so a wet baked road showed the
  lamps over it only where the screen-space reflections found them, and a lamp's glint is not on screen. Now the
  water on it reflects the sun (through its shadow) and the frame's clustered lights — point, spot, sphere, tube and
  rectangle, with their cookies and shadows — at water's reflectance (`WATER_F0`, 0.02) and its roughness, weighted
  by how much water lies there: `water_glints` in `baked_lit.wgsl` on the forward routes; on the G-buffer route the
  baked branch of `deferred_lighting.wgsl`, which `fs_baked` now tells how much water there is (RT3's `w`), through
  the lit path's light loop, taken out as `local_lighting`. On the forward-only path the baked-lit shader is now
  built with the lit shader's light definitions (`SceneState::forward_lights`, `forward_local_light_maps`), so a
  phone's wet road glints too. A dry baked surface is as it was: lit by its bake alone.
  Seen low along a road the glint is a streak towards the viewer, as wet asphalt shows a lamp. Tests:
  `a_wet_baked_road_glints_with_the_lamps_over_it` (a lamp changes nothing on a dry baked road; on a wet one it
  brightens 1040 pixels in a streak 56 down and 23 across), and the routes' parity test, now with a lamp, wet and
  dry. Leaving the glints out of either route, the lamps out of the G-buffer's, or weighting them by anything but
  the water turns them red.

- **The ground under cover stays dry in the rain: the rain map.** With `Renderer::wetness` on, a bridge's
  underside, a carport and the road under a parked car were as wet as the road in the open. Now, on the desktop, the
  scene's depth from straight above around the camera (`gizmo_renderer::rain_map`, 256 m a side, the camera at its
  middle snapped to whole texels) is drawn every frame the scene is wet — by the shadow pass's pipelines, every
  caster by both faces, gathered off screen as a shadow map's are — and a fragment that something lies over by more
  than a bias (`RAIN_MAP_BIAS`, 25 cm) takes no rain: `common.wgsl`'s `rain_exposure`, 3×3 comparisons, handed to
  `gizmo::surface::rain_on` as its new `exposure`, by the G-buffer, the lit forward shader and the baked-lit one
  alike, and looked up only on what faces up enough to take rain at all. The map is a layer of the sun's shadow
  array past the cascades (`csm::RAIN_LAYER`), so it takes no binding of its own — the desktop's lit layout has two
  sampled textures to spare — and the array holds that layer only while there is rain
  (`SceneState::ensure_sun_shadow_maps`'s `rain`; `shadow_rain_layer_view` is `None` otherwise, so a rain pass can
  never draw over a cascade). The scene block grew by its matrix and parameters (`rain_view_proj`, `rain_params`:
  3 312 B fixed; the light ceiling is 915). `nfsu2-gizmo`'s wet city: about 0.2 ms of GPU a frame. A second view far
  from the camera sees open sky past the map's edge, and the forward-only path has no map. Test
  `the_ground_under_cover_stays_dry_in_the_rain`: under a carport's roof the floor keeps its dry roughness (1000
  texels, none wet), the open floor and a sloped ramp beside it soak (6912 and 143 texels, none dry), and baked-lit
  and drawn forward the floor under the roof is the dry frame's to the byte. Ignoring the exposure, dropping the
  bias (the ramp's uphill texels then lie above it) or leaving the array without its layer each turns it red.

- **Screen-space reflections read their own half-resolution geometry: about a third cheaper.** The march read the
  full-resolution G-buffer's position at every step and the glossy resolve its position and normal at every tap —
  sixteen bytes scattered over four times the area of the pass that wanted them. A prepare pass (`ssr_prepare.wgsl`,
  `SsrState::record_prepare`) now writes, once a half-resolution pixel, the distance of its surface and its normal
  folded into two channels (`encode_octahedral` / `decode_octahedral`, new in `gizmo::common`); the march steps on
  the distance, and the resolve rebuilds a tap's position from it along the pixel's ray. `nfsu2-gizmo`'s wet city,
  Radeon 780M, three alternating pairs: 3.0 → 1.9, 4.0 → 2.6 and 4.3 → 2.6 ms for the reflections, the frame within
  0.18 of 255 on average. The GPU timer marks them apart now: `gpu.forward` is the opaque forward draws,
  `gpu.surface_effects` the reflections and the GI with the seen mask, `gpu.blended` glass, what blends, the forward
  motion and the fluid, `gpu.volumetric` the volumetric apply, `gpu.taa` the rest (the split as first written
  called the volumetric apply `gpu.screen_space` and counted the reflections as forward draws). Test
  `a_glossy_floor_spreads_what_it_reflects_and_streaks_it` adds a floor sloping sideways, where the resolve's plane
  test depends on the rebuilt positions: with the pixel's ray upside down — which leaves a level floor level, so the
  level case could not see it — the rough floor stopped spreading the reflection (4.20 px against 6.11).

- **For screen-space reflections a baked-lit surface stays forward and writes what they read beside its colour.**
  A baked-lit surface went through the G-buffer whenever reflections were on, and in `nfsu2-gizmo`'s wet city that
  route cost about twice the forward draw: six targets a pixel and the lighting pass, against one. Measured with new
  GPU marks, it was neither overdraw (a depth prepass left it as it was), nor the vertex stage, nor the `discard`; it
  is what the route writes. The reflections need only the surface's normal and roughness (RT1), where it is with the
  baked mark (RT2) and its reflectance (RT5's `w`). Now the route is chosen once a view by what reads the surfaces
  (`BakedRoute`): a decal, which is projected onto the G-buffer, still sends them through it; reflections alone have
  them drawn forward by `baked_lit.wgsl`'s new `fs_reflective`, which writes those three beside the colour, as
  `fs_baked` writes them (`DeferredState::baked_reflective_pipelines`, a pass before the forward world's); nothing
  draws them forward alone. Wet city, Radeon 780M: 14.3 ms a frame to 12.0, the picture within 0.4 of 255 on
  average. Found on the way, fixed with it:
  - The forward path drew a double-sided opaque baked-lit surface with the culling pipeline, so it lost its back
    faces there and kept them through the G-buffer. `SceneState::baked_lit_double_sided_pipeline`.
  - Screen-space reflections no longer count as a reader of the velocity target: they read its `zw`, the specular
    tint the G-buffer pass writes, never the motion (`velocity_read` named a temporal pass they do not have), and
    with them on, every surface drawn forward was drawn a second time into it.
  - The GPU timer's `gpu.geometry` is split into `gpu.prepass`, `gpu.gbuffer` and `gpu.lighting` (decals and the
    lighting pass) — the G-buffer's cost was hidden among the rest. (The forward stage's split, as first written,
    called the volumetric apply `gpu.screen_space` and left the reflections inside `gpu.forward`; see the entry
    above.)
  Tests: `a_baked_surface_draws_the_same_picture_on_each_of_its_routes` (renamed and extended) draws the baked scene
  — now with a double-sided wall seen from behind — on all three routes, dry and wet, against the forward path, and
  reads which route each took off the G-buffer (the reflective one writes RT2 and no albedo, the decal's both);
  `a_baked_floor_reflects_what_stands_on_it_and_the_sky_and_is_never_darkened` adds a matte floor that reflects
  nothing until the rain smooths it (1127 pixels redden), and now asserts no pixel at all darkens: the 2 to 7 it had
  allowed were the antialiasing pass blending the box's silhouette with the brighter floor beside it, off there.
  Culling the double-sided wall forward, sending the reflections through the G-buffer, leaving the reflective
  roughness dry or its position unwritten each turns them red.

- **Rain: `Renderer::wetness`.** A scene can be wet: `Wetness::new(level).with_puddles(share)`. What faces up —
  a road, a roof, a car's bonnet, by the geometric normal, so a wall stays near dry and a normal map does not
  speckle a road — darkens (soaked, its colour is 0.6 of the dry) and smooths (roughness at most 0.2), and puddles
  stand on the flat: mirror-still (0.03), flat whatever the normal map says, as dark as soaked ground, a metre
  to `puddle_size` across, covering the share of the ground asked for (the noise's threshold is fitted to its
  distribution: 0.2 and 0.5 cover 0.19 and 0.47 of a floor). One function does it for every lit and baked-lit
  draw on both paths (`gizmo::surface::rain_on` / `wet_surface`, for the engine's surface and a game's alike);
  glass and unlit surfaces are left alone. The reflections are screen-space reflections', which a wet baked city
  now has a reader for; on the forward-only path a puddle reflects the sky and the probes. One `wetness` row was
  added to the scene uniform (3 232 B fixed; the light ceiling is still 916), and the G-buffer shader now
  imports the whole scene block instead of a copy cut at `num_lights`. Tests:
  `rain_darkens_what_faces_up_and_leaves_a_wall_dry` (both paths: a wet floor keeps 0.84 of its light, a wall
  0.999, and a wetness of 0 is the dry frame to the byte), `puddles_cover_the_share_of_the_ground_they_are_asked_to`,
  and the baked forward/G-buffer parity test, now also in the rain. Leaving out the darkening, the facing-up test
  or the coverage fit turns them red. (What is under cover: see the rain map, below.)

- **Screen-space reflections are glossy: a rough surface spreads what it reflects over its lobe, streaked
  towards the viewer.** The march found one mirror-direction hit per pixel, and roughness only faded it
  (`fade_start`/`fade_end`): a glossy floor showed a sharp, fainter copy of the scene — on wet asphalt, glass. A
  glossy resolve now runs between the march and the apply pass (`ssr_blur.wgsl`, two half-resolution passes,
  `SsrState::record_blur`): the march leaves in alpha how wide the surface's lobe spreads what it found — α = r²
  as an angle, at the ray's length, seen from the reflected image's distance; on a miss, the ray's length on
  screen — and each pixel gathers its reflection over that width along the axis the surface's normal takes on
  screen, and over the width times N·V across it (a half vector tipped by δ turns the reflection by 2δ in the plane
  of incidence and by 2δ·N·V across it). So a lamp over a glossy road at a grazing angle is a long streak down the
  road and a thin one across, as on wet asphalt, and a mirror is left as it is. Only pixels of the same surface are
  gathered — on its plane, facing its way — and nothing is noise: drawing each pixel's ray from the lobe did the
  same with grain only TAA could take out, and a game may run without TAA. Test
  `a_glossy_floor_spreads_what_it_reflects_and_streaks_it`: a small red block over a metal floor, TAA off, spreads
  4.04 px down the screen over a polished floor and 6.64 over a rough one, 2.81 across; without the resolve the
  two agree, and with the two axes equal the streak is 5.78 down and 4.81 across.

- **Screen-space reflections march across the screen, and reach what stands far down a street.** The march
  walked equal **world** steps, `step_size × max_steps` = 20 m by default, so a reflection of anything further was
  never found — on a wet street, which shows the lights, signs and buildings a hundred metres down it, that was all
  of them. The ray is now projected and walked across the screen in at most `max_steps` equal steps (one a pixel at
  the finest), perspective-correct (`1/w` and `t/w` are what is linear on screen), until it leaves the screen or has
  gone `max_distance`; a hit is the ray passing a surface's depth within one step — from in front of its back
  (`thickness`) to behind its front — so a long step on a far stretch of road does not step over it; and five
  bisections place the crossing. Where in its first step each pixel starts is interleaved gradient noise moved by
  TAA's frame counter (`SsrState::upload`), so the steps' banding becomes grain TAA averages away; without TAA it
  holds still. **`SsrParams::step_size` is replaced by `max_distance`** (default 500 m — past where almost every ray
  has left the screen), and `max_steps` defaults to 48 (from 20). Test
  `screen_space_reflections_reach_what_stands_far_down_the_street`: a mirror floor shows a red tower 120 m off —
  333 pixels redden — and none of it with `max_distance` cut to the old 20 m.

- **A baked-lit surface goes through the G-buffer when something reads it there.** Baked-lit (`MaterialType::BakedLit`)
  was drawn forward only, so nothing that works from the G-buffer saw a baked world: screen-space reflections had
  neither a surface to reflect on nor a building to reflect, and a decal had nothing to land on. On the deferred
  path an opaque one now goes into the G-buffer (`gbuffer.wgsl`'s `fs_baked`) when the view has a reader for it —
  screen-space reflections on, or a `Decal` in the world — and the lighting pass finishes it as `baked_lit.wgsl` draws
  it: its baked light (RT3) times its base (RT0), the sun's share of it (`BAKED_SUN_SHARE`, shared by both shaders)
  darkened by the sun's shadow, plus ambient and emissive (RT5), fogged. RT2's `.w` marks it (`BAKED_SURFACE`), and
  SSAO and SSGI leave it alone: its baked light has its occlusion and its bounce. It writes its own depth rather
  than go through the prepass, which drawn twice cost more than shading the overlaps again (city, Radeon 780M: the
  route is +2 ms that way, +4.5 ms through the prepass). Without a reader the forward pass draws it as before — the
  route costs nothing a game does not use. The G-buffer's vertex stage passes the clear coat's roughness and the
  instance's cut-out in one location now: with the front-facing flag, the desktop's sixteen were all taken. Test
  `a_baked_surface_in_the_gbuffer_draws_what_the_forward_pass_drew` (now `a_baked_surface_draws_the_same_picture_on_each_of_its_routes`): a baked scene with the sun's shadow on it, a
  surface that receives none, the ambient and emissive knobs, a cut-out by vertex alpha and fog, drawn through the
  G-buffer and forward, agree to 2 steps of 255 but on a few silhouette pixels; the G-buffer holds them, and holds
  none with nothing reading them. Leaving out the shadow, the ambient, the fog or the cut-out's vertex alpha, or
  routing them always or never, each turns it red. Screen-space reflections give a baked surface all of its
  reflection: on a lit one they replace the environment the lighting pass put there, and a baked surface was given
  none — so it gets what the ray finds whole, and the environment where it finds nothing. Subtracting the
  environment instead darkened it where something stood (`a_baked_floor_reflects_what_stands_on_it_and_the_sky_and_is_never_darkened`:
  a red box on a smooth baked floor reddens the floor, the sky brightens 2132 pixels of the rest — 305 without it —
  and 2 silhouette pixels darken, against 253 before).

- **Every mesh's vertices go to the GPU packed: 60 bytes a vertex from 104.** `Vertex` stays what the engine builds,
  imports and keeps on the CPU; its buffers hold `GpuVertex`, each attribute in the narrowest format that still
  holds it — position and both UV sets as `f32`, the colour as half floats (a value above 1 kept, and the precision a
  colour decoded to linear needs at the dark end), normal and tangent as snorm16, joints as `u8` (a skin has 128 at
  most), weights as unorm8 rounded to sum to exactly 1. wgpu converts on fetch, so every shader, a custom
  material's included, reads the same `vec3<f32>`/`vec4<f32>` it did. A mesh's vertices are read once per vertex the
  GPU shades, and an integrated GPU reads them through the memory the CPU is using: in `nfsu2-gizmo`'s city
  (4.3 M vertices) the forward pass 7.0 → 4.5 ms on the Radeon 780M and 3.2 → 2.8 ms on the RTX 3050, paired runs,
  and the city's vertex buffers 446 → 257 MB. `ArenaStats::vertex_bytes` says what the arena's take. Test
  `a_vertex_survives_its_packing`; the GPU golden suite is unchanged by it, 220/220.

- **`TexturePool`: many textures of one size in a few shared arrays, materials from one array in one batch.** A
  batch is the buffers and the material's bind group, so objects with different textures never shared a draw: in
  `nfsu2-gizmo`'s city, 3 872 draws at the measured spot, and a third of the main thread was wgpu tracking every
  texture of every bind group set (`set_bind_group`, `merge_bind_group`). `renderer.texture_pool.colour(rgba, w, h,
  label)` puts a picture into a layer of a 2D array with others of its size — uploaded and mipmapped as
  `install_decoded_material_texture` does, then copied level by level — and `Material::from_pool` makes a material
  over the array's one bind group, its layer held for as long as a clone of the material lives
  (`Material::pool`). The instance carries the layer (`InstanceRaw::texture`, a tenth `vec4`: 160 bytes) and every
  shader that reads the base colour reads it through `base_colour(uv, layer)` from the material group's new binding
  8 (`texture_2d_array`; two white layers in a material that is not pooled, because a one-layer array is a plain
  2D texture to WebGL2). The forward lit shader carries the layer in the flat slot its glass volume had, now a
  `vec2<u32>`: its glass tier uses every location WebGL2 allows. City, highway spot, 1080p, paired runs: 3 872 →
  440 draws, frame ~18.2 → ~11.8 ms on the Radeon 780M and ~11.4 → ~5.9 ms on the RTX 3050 — the Bevy port of
  the same city draws there in 8.6–9.4 and 5.6–6.1 ms. Test `pooled_textures_draw_as_their_own_and_share_a_batch`
  (seven objects, three textures in one array and one of another size, through baked-lit, unlit, the G-buffer,
  the shadow map and a cut-out's prepass: the pooled frame equals the frame with textures of their own to the
  byte, from fewer batches); `the_forward_only_layout_fits_webgpu` measures the browser path's texture room against
  WebGPU's 16, which nothing did.

### Changed

- **Occlusion rides the metallic-roughness map's red channel** (glTF's ORM). The material group has
  no occlusion texture of its own any more: binding 5 is the surface's own textures. A material with
  a separate occlusion map has the two drawn into one texture on the GPU when it is built
  (`material_pack`); one whose maps are a single ORM image uses it as it is. `MaterialMaps::occlusion`
  and `MaterialBuilder::occlusion` are unchanged as sources; a shader of a game's own that read
  binding 5 as the occlusion map reads `t_mr.r`. WebGPU's 16 sampled textures a stage had left the
  forward-only layout one, which the surface's array needed.

- **`PhysicsWorld::state_hash` covers what a snapshot carries and no pose shows**, so its values
  change: the time not yet stepped, the weather, each body's sleep counter and gathered forces,
  what a joint's solve leaves in it — its reference pose, a hinge's angle, a slider's travel — and
  the contacts the last solve left, whose impulses the next one starts from (walked in pair order,
  so the slot a pair sits in does not count). Two
  worlds that differed only in one of these hashed alike and stepped apart, and two rollback peers
  agreed on them. The joint's were in `settings_hash` instead, so a world with a hinge changed its
  *settings* by stepping; they are out of it, and so is a fluid zone's fog, which only the picture
  reads. `tests/settings_hash.rs`.

- **A coloured island's blocks are solved four at a time with SIMD.** The blocks of a colour share no
  dynamic body, so `solver/wide.rs` packs them four to a `WideBlock` — a lane each, every row quantity
  laid out across the lanes as a `glam::Vec4` (SSE, NEON) — and runs the block step on the four at
  once: Box2D v3's wide solver, for the 3D block solver. The normal block through its inverse on all
  lanes, a lane with a contact pulling taking the active-set search alone; friction point by point;
  only the slots some lane uses. A block with rolling resistance, and the overflow colour, are
  solved one at a time as before; without SIMD (wasm without `simd128`) or with
  `ConstraintSolver::wide_blocks` off, every block is. On one thread at 60 Hz the sweep of a 1000-box
  pile 3.6 → 2.8 ms and of 4000 spheres 8.6 → 5.3; on all threads the pile's frame 3.25 → 3.0.
  `wide_solver.rs`: a stack of 256 boxes rests within 2 mm of where the scalar step rests it, at 60
  and 240 Hz — red with a sign flipped or an impulse dropped in the wide step.
- **A moving body's broad-phase leaf reaches ahead of it.** A body that left its fattened box was
  taken out of the tree and put back, and a settling pile's bodies did so on nearly every step: on
  4000 spheres at 60 Hz the reinsertions were most of the broad phase's 1.8 ms. A leaf remade for a
  moving body now reaches ahead along this step's displacement, four times it (Box2D's
  `aabbMultiplier`; `SpatialHash::insert_moving`, `DynamicAabbTree::insert_moving`): 1.8 → 1.3 ms,
  the narrow phase no slower. Only candidate pairs grow; every hash unchanged. 2 and 8 measured no
  better.
- **A big pile's solve: blocks inverted once, the warm start and the blocks' set-up on every thread.**
  A box face's four-point block ran the active-set search every sweep, a 4×4 matrix built and
  eliminated; its matrix is the same for the whole substep, so it is inverted once
  (`block::invert_block`) and a sweep answers with `λ = acc + A⁻¹·rhs` when every point pushes —
  the search's own first step — and falls back to the search otherwise. A coloured island's warm
  start runs colour by colour in the sweep's first stages instead of on one thread before it; its
  blocks and their inverses are built in parallel runs of whole manifolds; its colours go out in
  chunks of 8 blocks, not 32 (64 and 128 were slower, 4 no better); and the islands are built in
  order without a `std` hash map or a sort. The 1000-box pile at 60 Hz: 4.7 → about 4.0 ms a frame.
  `headless_stress_test` 3EB22613F8AEEB67 → 76D037779A3726E2 (the blocks' rounding; a change
  meant).
- **A sleeping body put somewhere by hand wakes.** Its `Transform` or `Velocity` written through the
  ECS, it stayed asleep where it was put: `tahterevalli` set its plank back level at a round's end,
  and when the plank had gone to sleep by then it hung level in the air. The sync now wakes a
  sleeping body whose pose or velocity differs from the physics world's copy — as Box2D's
  `SetTransform` does — on a full sync as on an incremental one. A body new to the world keeps the
  sleep it was spawned with. A velocity written to a sleeping body through the ECS so takes effect
  at once, where it was dropped (`sleeping_writes.rs` now asserts the move, and still that nothing
  is banked for later). `moved_by_hand.rs`, red with the rule taken out.
- **A solid contact that goes on reports `Persisting` only when asked for.**
  `PhysicsWorld::persisting_contact_events`, off by default: `collision_events` carries a contact's
  `Started` and `Ended`, and its `Persisting` on every substep between only with the flag on, as it
  always did before. Every pair's points on every substep were most of the narrow phase's bookkeeping
  — 6500 events of up to four points on a 4000-sphere pile at 60 Hz, written before and after the
  solve and copied again into the ECS's queues. Triggers are unchanged (`trigger_events` always
  reports `Persisting`); a Lua script's collision `"stay"` needs the flag (documented on
  `update_physics_api`). It also put `fracture_step`'s breaks right: it read every event, and a
  crate struck by a ball broke at its bottom corner, from its resting contact with the floor whose
  `Persisting` event carried the push of the blow; it reads the impacts now, as `FractureSystem`
  always did (`debris_comes_to_rest_on_its_own_shape` asserts the struck face). `contact_events.rs`.
- **A big pile's narrow phase: one contact cache kept in place, the pair query on every thread.**
  The contact cache was rebuilt every substep (three hash operations a pair, a map allocated and
  freed); it is one map now, each pair updated where it stands and a sweep at the end taking out the
  pairs not found again (`CachedPair`). And the broad phase's pair query on a tree of 1024 bodies or
  more splits its subtrees over rayon (`internal_pairs_parallel`; native only, the same pairs in
  another order, sorted after). 4000 spheres at 60 Hz: the narrow phase 3.46 → about 2.4 ms. Every
  hash unchanged. Split below that size it cost more than it saved: the 200-box tower ran
  140 → 215 ms, hence the gate.
- **A big pile solves faster: its per-contact passes on every thread, its rows' angular terms worked
  out once.** Profiled on `gizmo-godot-bench`'s 4000 spheres at 60 Hz, where one island holds 5800 of
  6500 manifolds and its solve is the whole solve: about half of it ran on one thread. The write-back
  moved each solved manifold into the contact cache, freeing the cached copy on the main thread —
  one buffer per pair per substep, allocated on another thread; the impulses and friction state are
  copied into the cached buffer now. `approach_speeds`, `prepare_contacts` and `record_sliding` run in
  chunks on rayon from 1024 manifolds, joined in order (bit-identical). And each row keeps `r×n`,
  `r×t₁`, `r×t₂` and their images through the inverse inertia, so the block solver's sweep reads a
  row's velocity as dot products and hands out an impulse as scaled sums, with no 3×3 product (Jolt
  keeps the same per row): the sweep on one thread 13.2 → 11.4 ms. Spheres at 60 Hz 14.3 → about
  13 ms a frame. Tried and dropped, as measured to change nothing: laying the rows out in colour
  order, balancing the colours. `headless_stress_test` A2C5AE085D5FA501 → 3EB22613F8AEEB67 (the
  same sums rounded in another order; a change meant).
- **A body lands on what it falls onto, at any substep rate; a speculative contact bounces once it has
  got there.** The narrow phase found a contact only once two shapes overlapped, so a body landed a
  substep's travel deep and was pushed back out: at 60 Hz a 50 kg box falling 2 m sank 6 cm, at 240 Hz
  a box dropped from 5 m came to rest 1.35 mm deep. A pair this substep's motion closes by more than the
  solver lets a resting contact sink (`slop`) now has its contacts before it touches: the two shapes
  tested where their velocities take them by the substep's end, each point brought back with its
  separation (`pipeline::near_contacts`; it works for every shape pair, trimeshes included), and the
  broad phase sweeps every moving body to where the substep takes it so the pair reaches it. Now
  2.7 mm and 0.05 mm (`golden_box_settling_on_the_ground`: 0.49865088 → 0.4999534, a change meant).
  Three things in the solve that only a CCD bullet's one-point contact had met: a bounce on a
  speculative contact had the gap still open taken out of it (a ball with e = 0.9 came back at 1.4 m/s
  of 5.4) — a bounce is now its whole target, as Box2D's restitution pass; a body held only by
  speculative contacts moved by its bounce over the whole substep, back from where it began, so a ball
  struck in a row gave its speed away without moving and the struck one passed the next — what the
  relax sweeps change is now added after it has got there (`bounces`, as the split-impulse path does);
  and the split-impulse bounce took one pass over a manifold's points, which for a box face's four
  overshot (two cars parted at 7.2 m/s where e = 0.3 gives 4.5) — it is swept until it settles.
  `landing.rs`; `joint_substeps.rs` asserts a heavy chain's landing (1.1 cm at 60 Hz, 3.6 before);
  `fast_bodies.rs`' row keeps order to five diameters a substep (160 m/s at 60 Hz, 80 before). Each
  piece red with it taken out. **Not closed:** at 320 m/s and 60 Hz (5.3 m a substep) two struck balls
  can end up in one place — not understood yet. The stress hash moves (a change meant).
- **Joints hold at any substep rate: they are solved at 240 Hz whatever the world's.** At 60 Hz a
  chain of eight 1 kg links ending in 50 kg came apart by 2.24 m (7.6 mm at 240), and a chain folding
  onto itself opened 33 mm (6). A joint no contact island holds is now stepped through the world's
  substep in as many steps as 240 Hz takes — each with its share of the gravity and forces, solved
  against the poses its bodies have reached, moving them on (`JointSolver::finish`, Box2D v3's
  substepping) — and moves exactly as it does in a 240 Hz world. A joint inside a contact island is
  solved, sweep by sweep, against where the island's solve has taken its bodies (`joints::Poses`),
  not where they began the substep: 8.5 mm for the folding chain. A joint's λ is over the time its
  pass covered, so its reported force and its break check read the same at every rate, and a warm
  start into a pass of another length is scaled to it. `joint_substeps.rs`, each test red with its
  piece taken out. At 240 Hz nothing changes (`headless_stress_test` unchanged). **Not closed:** a
  heavy body landing sinks a substep's travel into the ground before it is pushed out — 6 cm from
  2 m at 60 Hz, 4 mm at 240 — and opens the joints holding it for that frame; a contact found a
  substep late. (Closed by the entry above: 1.1 cm.)
- **A fast body does not tunnel, at any substep rate, CCD or not.** Discrete detection only kept up
  because the world ran at 240 Hz: at 60 Hz a 0.5 m sphere struck at 320 m/s passed the one it struck.
  A pair now closing more than half the sum of its two smallest half-extents in one substep
  (`closes_fast`) gets the speculative contact a CCD body gets, and the broad phase sweeps a body that
  moves more than half of its own (`moves_fast`) so the pair reaches it. It is the pair's size and not
  the body's: a 5 cm limb falling at 15 m/s onto thick ground meets it however coarse the step, and
  judged alone it took a lever-less speculative contact that slid `topcu`'s ragdoll on. A speculative
  contact that took an impulse now carries restitution too (Box2D's rule). `ccd_analytical`'s rungs 2
  and 4 and `ccd_bundle`'s contrast test proved the tunnelling; they now prove the stop. `fast_bodies.rs`
  at 60/120/240 Hz: a 2400 m/s bullet stops at a 4 cm wall; the striking ball never passes the struck one.
  **Not closed:** a body set moving inside a substep's solve — the second ball of a row — has no contact
  with the next until the step after, so it keeps order only while a substep's travel stays under
  4/3 m (80 m/s at 60 Hz, what 240 Hz gave at 320); closing it is a contact distance with real
  manifold points, a narrow-phase piece of its own. At 240 Hz `headless_stress_test` is unchanged.
  (Raised to 8/3 m by the landing entry above.)
- **A convex hull comes to rest, and sleeps.** A hull against a box or another hull went to GJK/EPA,
  which gives one contact point a step: a hull resting on a face had one support at a time, wandering
  between its corners, and rocked for ever. Six debris-shaped hulls dropped on a floor: none slept in
  ten seconds, each still turning at 0.02–0.15 rad/s and sunk 6–12 mm; a broken crate's pieces never
  slept and sank 1–7 cm (the test's 2.5 cm bound passed by luck). The faces are clipped to a patch of
  up to four points now, as box against box always was (`clip_polyhedra`): the hulls sleep in 1–3 s,
  the pieces of six throws all sleep, sunk 5–6 mm. `convex_hull_rest.rs`; `debris_comes_to_rest_on_its_own_shape`
  asserts every piece asleep and under 1 cm.
- **Springs, drives and fluid drag hold at any substep rate; static friction is a state.** The spring
  joint, a slider's suspension, a hinge's torsional spring and D6 drives were explicit, `(k·x + c·v)·dt`
  once a substep, which diverges once `(ω·dt)² + 2·c·k_inv·dt > 4`: they are solved implicitly now
  (`implicit_spring_impulse`), unconditionally stable and the same as `dt → 0`. A fluid zone's drag is
  taken implicitly too, linearised per cell — a small crate in the test pool left it at 13 km at 60 Hz.
  And whether a contact pays `μ_s` or `μ_d` is its state at the end of the last step
  (`ContactPoint::sliding`: Coulomb's hysteresis, a resting contact starts to slide only when static
  friction gave all it had), not its speed inside each sweep, which carried the step's `a·dt` — at
  60 Hz a box pushed at 95 % of its static limit slid 51.8 m in ten seconds. Each in a test at 60, 120
  and 240 Hz that is red with the old form (`implicit_springs.rs`, `a_small_crate_in_damped_water_settles_at_every_rate`,
  `static_friction_holds_and_gives_way_at_every_rate`). At 240 Hz: `headless_stress_test` unchanged,
  the golden friction stopping distance unchanged.
- **A world's physics substep rate is a choice.** `PhysicsWorld::with_substep_rate(hz)` (30–1000 Hz,
  `SUBSTEP_RATES`; `SubstepRateError` outside) builds a world that runs its whole pipeline `hz` times a
  second instead of the 240 it was fixed at — `DEFAULT_SUBSTEP_RATE`, bit-identical (`headless_stress_test`
  `93AAB528F6249F8B` unchanged). `substep_rate()`, `substep_dt()`; the ceiling on substeps per `step`
  is a time now (0.267 s, what 64 substeps were at 240 Hz). A snapshot carries the rate and a restore
  brings it back (the accumulator, warm-start impulses and sleep counters are in its units);
  `state_hash` mixes it in, so two rollback peers built at different rates never hash alike. The
  drivers step it in whole substeps: `PhysicsPlugin::with_substep_rate`, which also keeps a world the
  game inserted itself instead of replacing it; the app's fixed tick, `FixedPhysics` and `PlayLoop`
  check that their step is a whole number of substeps and log once when it is not
  (`substeps_per_tick`, `TickMismatch`); `FixedPhysics::for_world(&world, k)`; `simple_scene_update`
  steps a fixed 60 Hz tick through `FixedPhysics` and draws interpolated, as the `App` path does,
  instead of cutting the frame into 16 ms slices; Play-in-Editor keeps the edited world's rate; the
  demos that stepped a literal 1/240 step the world's substep. What a lower rate does to joints,
  springs, friction and fast bodies is the next step; at 240 Hz nothing changed.
- **A body at rest falls asleep under any gravity, and after a time rather than a count.** Sleep
  was counted on the velocity a substep had before its contacts were solved, which still held that
  substep's gravity: `g·dt` against the 0.05 m/s threshold is 0.041 under Earth's gravity at the
  world's 240 Hz — through by 9 mm/s — and 0.0625 under the −15 m/s² of `platformer`, where a box
  at rest never slept (nor would anything at any rate below about 200 Hz). The counters now advance
  after the contacts and the joints, on the velocity the substep ends with, and an island's sleep
  is decided after them; whether an island had a mover is judged on the velocity the last substep
  ended with. And the requirement is a duration, `RigidBody::SLEEP_TIME` (0.25 s, what 60 substeps
  were at 240 Hz): `RigidBody::sleep_steps(dt)`, `PhysicsWorld::sleep_steps()`;
  `advance_sleep_counter`, `sleep_eligible` and `update_sleep_state` take the step's count or
  length, and `SLEEP_FRAMES_REQUIRED` is gone. Over eight thousand-box piles a default-material pile
  sleeps at a median frame 825 against 900. `headless_stress_test` hash `93AAB528F6249F8B` (was
  `762BF756B589DE11`). `a_box_at_rest_under_a_stronger_gravity_falls_asleep` (red with the old order
  at −15), `the_time_to_fall_asleep_is_a_duration`. Found mapping what assumes the 240 Hz substep.
- **A bloom of 0 costs nothing.** The chain was drawn whatever its strength and then multiplied by
  it: 0.33 ms a frame at 1080p on an integrated GPU for a game that had turned bloom off. Skipped now
  when the strength written for the frame is 0 and there is no lens flare (which is drawn from the
  chain's first level); what the composite reads is cleared instead (0.04 ms). Ten thousand cubes,
  effects off, 2.0 → 1.73 ms. `the_bloom_chain_runs_only_while_it_adds_something`,
  `a_bloom_of_zero_is_drawn_as_none_and_leaves_nothing_of_the_last_frame`.
- **A renderer starts in half the time.** Every shader was composed by a composer of its own,
  which parsed and preprocessed the engine's six importable modules again — eighteen or so shaders,
  at every start. Sampled with eu-stack: nine of eleven samples of a windowed start in the composer,
  two in the driver's pipeline creation. One composer now serves every shader, its modules
  registered once (a game's surface module is added for its composition and taken out after). A
  windowed start to the first frame 0.63 → 0.29 s; Godot 4.7.2's is 0.33. Golden render tests on
  both paths unchanged.
- **The draw's per-object cache works in a windowed game.** The draw reads a copy of the game
  world, and nothing ran a schedule on the copy, so its change tick stood at 1 for ever: every
  "what changed since I last looked" asked of it answered "everything", and the cache that lets a
  still object skip the walk (`systems/render/kept.rs`) was emptied every frame — ten thousand
  still cubes took the whole way 1.2 million times in 120 frames, none of them from the cache.
  `Extractor::run` now moves the copy's tick on as it does the original's. Ten thousand cubes
  6.7 → 4.0 ms per frame (bloom, SSAO, TAA and volumetric off; 8.3 → 7.5 with the defaults), fifty
  thousand 21.4 → 13.5 — Godot 4.7.2 draws the same scene in 13.2. Found measuring the engine
  against Godot. `a_reader_of_the_copy_sees_only_what_the_last_run_brought`.
- **A large island's contacts are solved on several threads.** Islands were solved in parallel
  with one another, each by one thread, and a fallen pile is one island: a thousand boxes spent
  13.6 ms in the sweeps on one thread and 15.3 on sixteen. An island of at least
  `ConstraintSolver::parallel_island_blocks` (default 256) contact blocks is now coloured — no two
  blocks of a colour share a dynamic body — and swept colour by colour across up to nine threads
  (`solver/parallel.rs`): that pile 27.3 → 10.3 ms per frame, 4000 spheres 72 → ~35. Same bits on
  any thread count; islands under the threshold, with joints, or with a CCD body are swept serially
  and unchanged. Found measuring the engine against Godot 4.7.2 (`docs/ENGINE.md`).
  `tests/parallel_island.rs`.
- **A vehicle's powertrain says the rest of what a game's needs** (`nfsu2-gizmo`'s
  `MOTOR-NOTLARI.md` #21, which wrote NFSU2's around the engine's step: the throttle cut before
  it, engine braking taken off the wheels' spin after it). `VehicleTuning` gains a shift's two
  halves (`shift_cut_share`: the part with the clutch open, no torque, before
  `shift_torque_share` holds), a limiter's hysteresis (`fuel_resume_rpm`, state
  `VehicleController::fuel_cut`, `fuel_is_cut`), braking with the fuel cut
  (`fuel_cut_brake_share`, whatever the throttle — nothing is burning), and the overrun
  (`overrun_share`, the net crank torque scaled when the engine brakes harder than it drives).
  Each off by default. Two rules with them, which only a car that sets these knobs sees: no
  engine braking while a shift is under way or at idle (the clutch is open, or slips), and
  `shift_to` out of neutral or reverse takes no shift time (a pull-away, not a gear change).
  `a_shift_has_two_halves_a_limiter_holds_its_cut_and_the_brake_has_three_shapes`.
- **`sabir`, a game of Klondike** — the engine's first card game: seven columns, the stock, four
  foundations; a card and the ones on it dragged together, a double click sends one home, undo,
  a new deal, and the rest played out by itself once every card is face up. Each move slides from
  where it was (`UiTransform` and `UiTween`). `--test` checks the rules, a drag, a double click and
  a click on the stock with the real pointer, and a greedy game for 52 cards each once. It found:
  - **No double click.** `DoubleClicked`, in `ButtonBundle` beside `Clicked`: the frame a second
    click completes within half a second (`DoubleClicked::WINDOW`) of the first on the same element,
    in real time; a third quick one starts again. `two_quick_clicks_are_a_double_click`.
  - **A label could not be set in from its box's edge.** A `Text` on a UI node sat on the node's
    very corner whatever its padding; the position it carries is ignored there. It is placed in the
    content box now — inside the padding and border, as the node's children are: `Node::inset`
    (written by the layout, scaled with it), `content_position`, `content_size`. A label on a padded
    node anchored to a corner moves in by the padding; a centred one with even padding stays.
    `a_node_carries_its_padding_and_border_as_its_inset`.
- **An Android game survives the screen going off, or the home button, while it starts.** The
  renderer's pipelines — some fifteen seconds on an Adreno 618 — were built inside the first
  `resumed`, on the event loop's thread, and the system waits on that thread at every turn of the
  app's life: a pause in those seconds held its UI thread 14.8 s, input waited more than eight, and
  it killed the game (`Input dispatching timed out … FocusEvent(hasFocus=false)`), or the game came
  back with nothing on the screen. They are built on a thread of their own now while the loop goes
  on answering: `Renderer::start` does what touches the window — instance, surface, adapter, device,
  the surface configured — and `RendererStart::split` hands the rest (`RendererGpu::build`) away;
  `Renderer::attach_surface` puts them together, with a new surface where the window went and came
  back meanwhile. Every native app starts so; `Renderer::new` is the two on one thread.
  - **Fixed with it:** the loop ran with `ControlFlow::Poll`, so with the screen off — Android stops
    the redraws and keeps the window — it went round with nothing to do, a core at 100 %. It waits
    now (`ControlFlow::Wait`); every frame still asks for the next.
- **The forward-only path draws a decal over its own pixels only.** Its lit pipelines had the decal
  code in them while a frame had a decal, and an Adreno 618 paid about 5 ms for it over every lit
  pixel. They are built without it now. The opaque lit draws a decal's box meets are drawn a second
  time through the lit shader with `DECALS` (`DecalRedraw`), inside the decals' rectangle on the
  screen (`decal::screen_rect`) and `Equal` to the depth the first draw left — the lit shader's
  position is `@invariant`. One 4 m decal costs Nişancı 100.5 fps against 115.0 without; 78.8 the old
  way. A blended surface no longer takes decals there, as it never did on the desktop.
  `a_decal_has_no_holes`; the decal tests pass on both paths.
- **The GPU particles step and draw the live span of their ring, not the whole of it.** While a
  single particle was alive, the compute pass and the draw covered all 100 000 slots every frame.
  They cover the span from the oldest spawn that can still have a particle alive to the last one
  written now (`GpuParticleSystem::live_span`, `set_span`, `first_particle`; the step reads it as
  `ParticleSimParams::span`; a span that wraps past the ring's end is two draws). An emitter of 500
  a second on an Adreno 618 cost Nişancı about 3 ms, about 0.9 now (89.6 → 108.0 fps, 119.0 with
  none). `render_pass` and `record_veil` draw the span and no longer take a count.
  `the_live_span_starts_at_the_oldest_spawn_still_alive`; the GPU step test checks that a wrapped
  span steps its slots and nothing else.
- **The browser and the phone draw the volumetric light.** The desktop's march, on every path: it
  is built over the renderer's depth (`VolumetricState::new`, `resize` and `set_march_divisor` take
  the depth view where they took the `DeferredState`), and the veil it splits the air at is drawn
  through the shadow pipelines from the camera (`VolumetricState::veil_pass`, `write_veil_pass`),
  where it was drawn through the G-buffer's prepass. `Renderer::keep_gbuffer_readers` keeps it.
  docs/ENGINE.md §3 item 6, now closed. Its nine GPU tests run on both paths.
  - **Off by default there** (`volumetric::ENABLED_BY_DEFAULT`; a game sets `enabled`), and a
    quarter of the frame's size each way when on (`DEFAULT_MARCH_DIVISOR`): on an Adreno 618 it
    took Nişancı from 119.6 fps to 30.1, 54.3 at a sixteenth of the pixels, and 61.7 with the
    cuts below (114.1 / 121.9 off, in the same sitting).
  - It is skipped where nothing scatters (`VolumetricState::set_frame_scatters`, `draws`), and with
    nothing that blends neither the veil's pass nor the full-screen pass of the air behind it is
    drawn (`veil_stale`, `veil_drawn`), on both paths.
    `the_air_after_a_pane_has_gone_is_the_air_of_a_frame_without_one`.
  - **Fixed:** the air the sun's cascades do not reach had no sun in it — past their distance,
    outside their map, and in a frame that draws none. It takes all of it now, as a surface there
    is lit. The forward-only path's one cascade is fitted to the scene's depth, so there every ray
    past the scene was dark.
- **The browser and the phone draw decals, lit.** The forward-only path's lit shader projects each
  decal over the surface it shades before the light, as the deferred pass paints the G-buffer's
  albedo — the same projection and blend, the surface's normal and metal kept — in a tier built
  only while a frame has a decal. A fragment reads its cluster's decals (their lists follow the
  lights' in the cluster table: `ClusterAssignment::with_decals`, `clustered::assign_decals`,
  `decal_sphere`), their textures from an array of sixteen 256² layers (`decal::ForwardDecals`),
  copied from the base colour the decal's bind group was made with
  (`AssetManager::base_colour_view_of`, `AssetManager::made`). The `Decal` API is unchanged.
  docs/ENGINE.md §3 item 6 (the owner's choice: in the lit shader).
  `a_decal_is_lit_as_its_surface_is`, `a_textured_decal_shows_its_texture`, and `decals_reach_the_frame`
  on both paths.
  - **Fixed:** a decal was placed by its `Transform` alone, so one parented to an entity that had
    moved was drawn where the entity started; it is where its `GlobalTransform` is
    (`a_parented_decal_is_drawn_where_it_is_in_the_world`).
- **The browser and the phone draw the GPU particles and the fluid.** The forward-only path built
  neither; its particle and fluid tests run on it now (the fluid's skipped there in silence).
  docs/ENGINE.md §3 item 6.
- **The GPU fluid is built when a scene first has a `FluidSimulation`, as large as it asks**
  (`Renderer::fluid_or_build`, built again larger for a larger ask). Every renderer built one of a
  hundred thousand particles, with six screen-sized targets, for scenes that never had water, and
  sorted all of them each step for a scene of three thousand. `gpu_fluid` is `None` until then.
  - **Fixed:** the simple scene and `with_scene_render` took the fluid away at their setup, so a
    `FluidSimulation` in a game built on either ran no water. Neither touches it now;
    `RenderContext::disable_gpu_compute` leaves it alone too (it would be built again the next
    frame). `the_fluid_is_built_when_a_scene_first_has_one`.
- **A rigid body's `Transform` is its world pose, whatever its parent.** A body is a root of the
  transform propagation: its parent organises the hierarchy and does not carry it, and what hangs
  under a body is local to it as before. The physics and everything that reads a body's pose
  already took it as world, and the render composed it with its parent. So a box parented under a
  parent turned and set ten metres off was drawn ten metres from where it fell. `world_matrix`
  stops at a body, and `set_parent_keeping_world_pose` links a body without touching its pose. A
  game that parented a body under a moved parent and relied on its being drawn there must place the
  body in world space. docs/ENGINE.md §3 item 7, the owner's option (a).
  `a_body_is_drawn_where_the_physics_has_it_whatever_its_parent`.
  - The fighters' hitboxes stop at a body too: a fighter body under a moved group swung its fist
    from the group's place (`a_body_fighter_under_a_group_hits_where_it_stands`).
  - The editor moves a group whole: the gizmo and the inspector's Transform rows carry the bodies
    under a moved entity by its change in the world, in the same undo
    (`a_dragged_group_carries_its_body_and_one_undo_puts_both_back`,
    `a_group_moved_in_the_inspector_carries_its_body`).
  - **Fixed:** the gizmo of a child stood at the child's local position read as a world one, away
    from where the child is drawn; it stands at the world pose and writes the drag back local
    (`a_childs_gizmo_stands_where_it_is_drawn`). An inspector drag's undo missed its first frame.
- **The studio's Scene panel is drawn through the game path too, and the studio's own renderer is gone.**
  - The panel is `draw_camera_into` with an editor's `ViewOptions`: the furniture, the toolbar's
    shading, and the editor's lines.
  - Gone with the old path: its batcher, cull loop, shadow, main and transparent passes, some
    1 800 lines (`render_pipeline/{batching,passes}.rs` and most of `mod.rs`).
  - Routed through the game path as an experiment, 27 of the 30 pixel tests passed as they were.
    The other three asked for the `ViewOptions` that went in beforehand.
  - **The editor's own lines** (`gizmo::renderer::EditorLines`, new) are drawn into the Scene panel
    alone. They are the game camera's frustum while editing and the collider overlay
    (`physics_debug_lines`, new, which `physics_debug_system` now calls). The overlay was written
    into the game's `Gizmos`, which the game path draws into the Game panel too.
  - `ViewOptions::without_grid()` (`Renderer::hides_grid`) carries the grid preference.
  - **Culled by the camera it draws from** (the owner's choice, 2026-11-22). While editing, the Scene
    panel culled against the game camera's frustum, so what the game camera did not see vanished
    from the editor. A red box was also drawn around every object that passed. Both are gone; the
    game camera's frustum is still outlined in green.
  - **`tests/render_parity.rs`** compared the two paths, and nine of its tests and its capability
    inventory have nothing left to compare. They are replaced by
    `the_studio_draws_both_panels_through_the_game_path`: both panels call `draw_camera_into`, and
    the studio's render code sets no pipeline and begins no pass but the window's clear.
  - New pixel tests cover what had none: the furniture, the collider overlay, and a hidden Game
    panel left untouched.
  - The shadow-only test now counts only a real draw (more than 8/255). On the game path a
    shadow-only caster is in the box the cascades are fitted to, and moves the frame's lighting by
    1/255 at most.
  - The editor's SSAO switch stays disabled, with its true reason: the panels show SSAO as the game
    sets it.

- **Every crate declares the MSRV.** `[workspace.package]` said `rust-version = "1.96"` and the `msrv` CI job
  builds on it, but no crate inherited it, so crates.io showed none and a dependent's MSRV-aware resolver saw
  none. All workspace members now carry `rust-version.workspace = true`, and `gizmo-engine` the workspace's
  keywords and categories. Cargo 1.100 says so itself: it warns about a `workspace.package` field no member
  uses, which is how this was found.

- **The chunk streamer hands out entities, not their bits.** `ChunkManager::register_entity` took an `u64`
  and the unload callback got a `Vec<u64>`, so every caller wrote `e.to_bits()` going in and
  `Entity::from_bits` coming out. **Breaking:** `register_entity(coord, entity: Entity)`,
  `chunk_entities: HashMap<ChunkCoord, Vec<Entity>>`, and the unload callback takes `Vec<Entity>`.

- **`PhysicsMetrics::print_hud` is `PhysicsMetrics::log_debug`.** It drew nothing and printed nothing: it
  emits one `tracing` event at debug level, which its own doc had to explain. **Breaking** for the name.

- **The fluid shaders' struct sizes are checked at compile time** (`gpu_fluid::types`), on every target. They
  were four unit tests, which said nothing on a target that does not run tests.

- **Host-only dependencies sit in the target tables that use them.** `demo-android` (and its two siblings)
  name `gizmo` and `games` only in `android_main`, and `demo-web` names `gizmo`, `games` and `log` only in its
  wasm entry point. They were plain `[dependencies]`, so a desktop build compiled the engine and every game
  for a crate that is empty there. `gizmo-editor`'s `rfd` likewise moves to its native table: every file
  dialog is native-only. Cargo 1.100's `unused_dependencies` lint found them. `gizmo-app`'s `pollster` moves to its native
  table too: only the desktop blocks on the renderer's set-up.

- **Feature sets that linked a crate and never used it.** The feature-powerset gate, run with cargo 1.100,
  showed four:
  - `gizmo-app`'s `backtrace` and `rfd` were unconditional, but only the panic hook installed with a window
    uses them. `window` now enables both.
  - `gizmo-app`'s `ai` feature registered `NavAgent` and `BehaviorTree` with the scene format and did
    nothing else, so without `scene` it linked `gizmo-ai` for nothing. The facade always turned it on. It is
    part of `scene` now, which also means a `scene` build without `ai` no longer drops those two components
    on save. **Breaking:** `gizmo-app`'s `ai` feature is gone.
  - The facade's `physics-dynamics` and `physics-soft` did not turn on `physics`, while everything they feed
    (`gizmo::physics`, the scene registration, the vehicle step) is behind it. They imply it now.

- **`SceneState` holds the forward pipelines as one `CorePipelines` (`SceneState::core`), and the renderer is
  put together from its parts without copying them field by field.**
  - The 23 forward pipelines `build_core_pipelines` makes were copied into as many `SceneState` fields twice:
    once building the state, once on every rebuild (a shader reload, a change in the forward path's lights).
  - `renderer/construction.rs` then copied the whole `SceneState`, and the whole `PostProcessState`, into new
    ones field by field. That was over a hundred lines that were the values themselves, and a new field had
    to be added in three places.
  - Now the state holds `CorePipelines` whole, a rebuild assigns it, and construction moves the two states.
  - **Breaking:** `scene.render_pipeline` is `scene.core.render`, `scene.sky_pipeline` is `scene.core.sky`, and
    so for all 23 (the `_pipeline`/`_pipelines` suffix dropped, `lit_lobes` → `core.lobes`). `CorePipelines`
    is public, `crate::pipeline::CorePipelines`, its fields documented as the state's were.

- **The sun's shadow array is cleared in one pass, where the device can.** Each cascade's pass cleared its
  own layer, which is a clear of part of the texture. A driver need not fast-clear that: Mesa's RADV does not,
  and wrote every texel of the four layers instead.
  - Measured on a wet drive in `nfsu2-gizmo` (1080p, AMD 780M): of the shadow maps' 0.9 ms, the cars drawn into
    them took 0.25. Replacing the clears with loads, for the measurement, read 0.25.
  - Now `passes::shadow::clear_sun_layers` clears every layer at once, the cascades and the rain map's, in a
    multiview pass. The device asks for `MULTIVIEW` and its view count where the adapter has them. The
    cascades and the rain map then load; without the feature each still clears its own layer.
  - The same drive: shadow maps 0.9 → 0.3 ms, the rain map 0.2 → 0.1.
  - `a_shadow_map_forgets_last_frames_casters`: a cube that stops casting leaves no shadow the next frame.
    With no clear the cascades read nothing at all, and the test fails.
- **A solid shadow caster binds the pass's one material group.** Its pipeline has no fragment stage and its
  vertex stage reads no material, so group 1 is there for the layout alone. Bound each its own, a car's two dozen
  parts were two dozen draws in every cascade where the plan's multi-draws could make them one. The drive's
  recording of the shadow passes: 0.2 → 0.1 ms of CPU.

- **The bloom is a mip chain, as Unreal's and Call of Duty: Advanced Warfare's are.** It was a 9-tap separable
  blur of the full frame: a halo a couple of pixels wide, which barely left a small source, at three full-frame
  passes.
  - Now the bright part is filtered down a chain of half-size levels with Jimenez's 13 taps ("Next Generation
    Post Processing", 2014), seven of them at 1080p. On the way back up each level takes
    `Renderer::bloom_scatter` (0–1, default 0.7) of the one below it, spread by a tent, and keeps the rest
    (the up pass's blend constant). The first level, half the frame's size, is the bloom the composite adds.
  - The weights add to one, so the light it spreads is the same at any scatter: 2,560 of a square's 2,560 at
    scatter 0, 2,554 at 0.7, 2,549 at 0.95, with 0, 20 and 60 % of it beyond 32 px
    (`the_bloom_keeps_the_light_it_spreads_and_spreads_it_further_with_the_scatter`, in `gizmo-renderer`).
  - Round a saturated cube a ring 32–56 px out reads 82.6 at the default against 57.3 without bloom; the old
    blur never reached 25 px (`bloom_reaches_across_the_frame_as_far_as_the_scatter_sends_it`).
  - **Breaking:** `Renderer::bloom_radius` and `bloom_iterations` are gone, and with them
    `post_process::blur_steps`, `create_blur_buffers` and the blur's buffers, groups and pipelines. In their
    place are `bloom_scatter`, `PostProcessState::bloom` (a `BloomChain`) and `bloom_pipelines`.
    `create_post_textures` returns the chain.
  - **The default intensity is 0.5, from 0.8** (`post_process::DEFAULT_BLOOM_INTENSITY`, which the renderer,
    `PostProcess` and the uniforms' defaults all read): Unreal's share. Its bloom adds six blurs at 0.675,
    tinted to about 0.54 of the frame's light; these levels add to one, so the intensity is that share. 0.8
    suited a blur a couple of pixels wide, where most of what it added fell back on the clipped highlight that
    made it; spread across the frame, 0.8 of the sun's reflection in a mirror whitened the whole mirror.
  - Five tests that measure something else turn the bloom off: two mirrors' colours, a sphere light's
    saturated area, a volume's depth glow and the fluid's extent. The wide bloom spread their highlights over
    what they read.
  - The forward-only path builds no bloom pipelines at all; its shader's empty stand-ins are gone.
  - A wet drive in `nfsu2-gizmo` (1080p, AMD 780M): bloom 1.0 → 0.4 ms.

- **The bloom's extract blurs along X on the way.** The bright part used to be written whole into its own
  target and read back by the first horizontal blur: a full frame's write and read. Now `fs_bright_extract`
  takes the first round's horizontal blur straight off the frame. A tap between two pixels weighs the bright
  parts of both as bilinear filtering did, and the frame's edge clamps as the sampler clamped.
  - The sums are the same: `bloom_radius_and_iterations_widen_the_halo`'s rings read alike to the last
    digit, at a radius of 1.5 over two rounds too.
  - That test now holds the halo continuous in the radius: radius 1.99 must spread it as 2 does. Rounding a
    fractional tap to a pixel read 90.15 against 94.73 and fails it.
  - A wet drive in `nfsu2-gizmo`: bloom 1.3 → 0.9 ms.

- **The reflective baked-lit pass writes the surfaces' velocity as it shades them.** The forward motion pass
  drew every forward-drawn surface a second time, only to write how it moved. In a baked-lit city that is as
  many draws as the frame itself: 0.9 ms of a wet drive in `nfsu2-gizmo` (1080p, AMD 780M).
  - On `BakedRoute::Reflective`, `fs_reflective` now writes RT4 beside RT1, RT2 and RT5, as `fs_motion` does.
  - Its pipelines take the motion's group at 5, and the motion pass leaves those surfaces out.
  - The same drive: motion 0.9 → 0 ms, for 0.3 ms more of forward; GPU 15.8 → 15.4 ms.
  - `what_is_drawn_forward_writes_how_it_moved` covers the route: −0.0764 against the G-buffer's −0.0764.
    Writing a zero velocity there fails it.

- **The z-prepass lays the solid baked-lit surfaces' depth too, so the forward pass shades each of their
  pixels once.** They were left out on the reasoning that shading an overlap again costs less than drawing
  everything twice. But a city's streets are layer on layer, and a wet one's shading (rain, ripples, puddles,
  every lamp's glint) is dear.
  - Each is drawn with its own vertex stage, `baked_lit.wgsl`'s, now `@invariant`
    (`SceneState::baked_lit_depth_pipelines`), so the forward draw meets the depth exactly.
  - The frame is unchanged: a street view of `nfsu2-gizmo`'s city matches the old one to the byte, and so
    does one with a car parked in it.
  - `nfsu2-gizmo`, 1080p, AMD 780M: a wet street view's forward pass went 11.9 → 6.3 ms, and a dry one's
    8.4 → 4.7 ms, for 1.6 ms of prepass. A wet drive's went 5.1 → 3.2 ms, for 0.6 ms.
  - A cut-out stays out. Its prepass would need a fragment stage that samples and discards, and the leaves
    and fences that cut hide little: the same views cost 0.2 ms more and saved nothing.
  - `a_solid_baked_wall_keeps_the_g_buffer_from_what_stands_behind_it_and_a_cut_out_does_not`.

- **The volumetric light integrates each local light once a ray, over the whole chord its sphere cuts from the
  ray.** Each step used to integrate its own stretch of every light its cluster listed, so a lamp a ray passed
  near was integrated once for each step it touched. A drive down a lamp-lit street spent 5.7 ms of GPU on the
  haze. Now a per-ray set of the lights already done (a bit each of the frame's 256) lets each light be taken
  once, over its chord ∩ the ray, still cut at the veil and short of the surface for a light that casts a
  shadow. The quadrature is three-point Gauss–Legendre over each of as many equal pieces of the chord's angle as
  keep a piece within π/4. Five points over the whole chord were 10 % low and split at a veil did not add up to
  unsplit. The air is what the stretches gave: `a_smoke_splits_the_volumetric_air_as_a_pane_does` reads 661.4
  clear against 661.1 before, and the split still adds up within 0.5 %. The same drive: haze 5.7 → 4.3 ms.

- **A local light's air is integrated over each stretch by quadrature, not drawn at a random point: no grain.**
  The volumetric light took each stretch's window, phase, cone, cookie and shadow at one point drawn by the inverse
  square (equiangular sampling), turned each frame for TAA to average. Unbiased, but each pixel's halo was a grain
  of its own, which TAA averaged only while the camera stood still: driving, `nfsu2-gizmo`'s street lamps were
  dust ("toz taneleri gibi", the user, 2026-11-20). In the angle the stretch spans from the light the inverse square
  is flat (`du/(b² + u²) = dφ/b`) and the rest turns smoothly, so the stretch is now three-point Gauss–Legendre over
  the angle (`stretch_air`): the same on every frame and pixel, a lamp's halo a round glow. Two points were 11 % out
  over a 6 m stretch passing a lamp, where the phase falls from 0.61 in front of it to 0.02 behind
  (`a_pane_shows_the_air_behind_it_as_much_as_it_lets_through`); three are 2 %. With fewer, longer steps, which
  the quadrature allows (`nfsu2-gizmo` marches 5), the city's haze costs what the drawn point did: 1.9 ms of GPU,
  wet, on an AMD 780M.

- **The volumetric light's local lights scatter by the inverse square, through the phase function, and only
  from their cluster.** A point, spot or rectangle light lit the air by `(1 − d/r)²` inside its radius — no
  inverse square, no phase — so a lamp lit the air nearly as brightly a radius off as at the bulb, and
  `nfsu2-gizmo`'s street of lamps (each a thousand-odd at 13 m, as their surfaces need) filled the frame with
  fog: the median went 13 → 113 at the faintest scatter. Now a light's air is what it gives a surface there
  (the inverse square, windowed at the radius), scattered towards the camera by the Henyey-Greenstein phase as
  the sun's is; the inverse square integrated over each step's stretch of the ray exactly
  (`∫ du/(b² + u²)`), and the rest — window, phase, cone, cookie, shadow — taken at a point of the stretch drawn
  by it (equiangular sampling, Kulla & Fajardo 2012) and turned each frame for TAA to average. A ray passing a
  bulb gathers its halo whatever its step; sampled evenly, a sky ray's 6 m steps missed it. The stretches tile
  the ray (`[k·step, (k+1)·step]`), are cut at the veil for the front/behind split, and end short of the
  surface by the shadow's bias for a light that casts — `a_lamp_behind_a_wall_lights_no_air_in_front_of_it`
  went from 6.4 of 1 250 to 0. The march walks only its cluster's lights (the clustered lists, on the global
  group), skips a light whose sphere misses the stretch, and skips the sun's cascades when `sun_scatter` is 0.
  `VolumetricParams::bulb_scatter` defaults to **0.0005**, a thin haze (0.0008 under the old falloff; matching that
  falloff's air two metres from a light took 0.04, a fog that turned every ray near a light white). The inverse
  square keeps `light_falloff`'s 10 cm core, so a camera standing in a light — a reflection probe at a lamp — sees
  air, not an infinite halo. Tests re-measured where they encoded the old falloff's spread: the parameter test's
  bulb value (0.03, sixty times the default, as 0.05 was),
  the wide spot's outer thirds (0.18 of the middle, from 0.2), the smoke's numbers.

- **Auto exposure is metered by the frame's log-average, not its mean.** Its key, 0.18, is Reinhard's, and his key is
  a fraction of the log-average luminance; the engine measured the arithmetic mean instead, where a few bright pixels
  carry the number — on a night street, its lit windows and a bumper under headlights darkened the whole street for
  them. `luminance::Metering` (`Mean`, the default, and `LogAverage`: `exp(mean(ln L))`, each texel floored at
  `LOG_AVERAGE_FLOOR`, 10⁻³, so a black sky does not drag it to `ln 0`); `LuminanceReduce::with_metering`; auto
  exposure builds its sensor with `LogAverage`. Tests: `the_log_average_is_the_geometric_mean`,
  `a_few_bright_texels_carry_the_mean_and_not_the_log_average` (2 % of a dark frame at 50: the mean twentyfold, the
  log-average 15 %), `exposure_is_metered_by_the_log_average` (half 0.1, half 1.0 snaps to 0.569; by the mean, 0.327).

- **`Renderer::exposure` is gone: nothing read it.** The frame's exposure is the camera's (`Camera::exposure`, applied
  once in the composite over the whole HDR frame); the renderer's field, 1.15 by default and documented as "applied
  before tone mapping", was read by no path. A game setting it got the same frame — `nfsu2-gizmo` set it to darken its
  night and measured the median unmoved at 0.75 and 0.6 alike, and `demo/src/bin/anisotropy.rs` had found the same
  thing before and moved its slider to the camera, leaving the field where the next caller would find it.

- **A spot light is culled, ranked and clustered by the sphere around its cone, and a light gives nothing where it
  cannot reach.** A spot was bounded by its whole reach, so a car's headlights (45 m) were listed in every cluster
  within 45 m of the car, the road behind it too, and every fragment there sampled the beam's cookie before finding
  it outside the cone. `spot_bounds` is the smallest sphere around the capped cone — centred on the axis
  `r / (2 cos θ)` from the light, of that radius, smaller than the reach below 60°, holding nothing behind the light
  (`a_spot_s_bounds_hold_its_cone_and_nothing_behind_it`). And the lighting loops (`baked_lit.wgsl`,
  `deferred_lighting.wgsl`) skip a light whose falloff or cone is zero at the fragment before its cookie, its shadow
  or its shading. `nfsu2-gizmo`'s sixteen headlights cost the dry city 1.25 ms of forward GPU time at first, 0.8
  with the skip and 0.5 with the bounds (AMD 780M, paired runs).

- **Clustered light assignment builds each cluster's bound once a frame: 0.75 → 0.14 ms at 256 lights.** Each
  cluster's bound is the AABB of eight corner points. It was rebuilt inside the light loop — for every light,
  for every depth slice it spans, all 144 tiles — about 40 000 bounds a frame at 256 lights where the grid has
  3456. `nfsu2-gizmo`'s city, its 2,233 street lamps spawned as point lights, filled the light array, and the
  frame's setup grew 0.7 → 2.0 ms on the CPU; with the bounds built once, 0.5 → 0.8 ms. The lists are the same
  for every cluster, in the same order: `the_assignment_is_the_per_light_bounds_one` keeps the old build as its
  reference and compares all 3456 clusters over 300 lights and two depth ranges. Numbers from
  `benches/clustered_bench.rs`; ENGINE.md §3 has the table.

- **`Vertex::desc` is `GpuVertex::desc`, and a buffer handed to `Mesh::new` holds `gpu_types::pack_vertices(vertices)`.**
  A pipeline of a game's own describes its vertex buffer with `GpuVertex::desc()`; a buffer built from
  `cast_slice(vertices)` is caught by the size check `Mesh::new` already had, which names `pack_vertices`.
  `Renderer::create_mesh`, `Mesh::from_vertices` and every constructor that makes the buffer pack it themselves.

- **A custom shader that declares the instance struct declares `texture: vec4<f32>` after `optics`**, and one that
  builds a `SurfaceInput` sets `base_layer`; `CustomMaterial::from_wgsl` names both sizes when the struct is
  short. A shader-graph `Texture` node reads the base colour through `base_colour`, so it follows a pooled
  material's layer.

### Removed

- **`AudioManager::set_sink_bus` and `Mixer::set_sink_bus`.** A sound is summed on the bus it starts on
  (`PlayOptions::on_bus`), and one bus's sum cannot be moved into another's; the calls moved only
  the sound's price, which a bus effect or a send would no longer have followed.

- **`gizmo::systems::render::record_forward_decals`, `DecalState::{forward_pipeline, depth_bgl,
  create_depth_bind_group}` and `decal_forward.wgsl`.** The forward decal pass was the editor's,
  for an editor that drew forward; since 2026-11-22 the editor draws through the engine's deferred
  path, and nothing called it. It blended a decal unlit into the lit image, which is not what the
  forward-only path needs either (ENGINE.md §3).

- **Breaking: `EditorState::fight_hud` and `FightHudState`**, the editor's own copy of the fight's
  state, and the Game panel's egui HUD they fed: the HUD is the game's now (see Added).
- **Breaking: `gizmo_ai::navmesh` (`NavMesh`, `NavMeshConfig`, `NavMeshStats`, `NavPoly`).** A
  second navigation structure beside `NavGrid`, used by nothing in the engine, a game or a test. It
  was built from the same flat rasterisation of static colliders, with one Y per polygon,
  `agent_height` and `max_slope` carried but never enforced, and paths through shared-edge
  midpoints with no smoothing, where `NavGrid`'s are smoothed with clearance. The names that
  called the grid's rebuild a navmesh's follow it: `ai_navmesh_rebuild_system` is
  `ai_nav_grid_rebuild_system`, `SceneSettings::rebuild_navmesh_request` is `rebuild_nav_grid_request`,
  and the editor's *NavMesh Kur* is *Gezinme ızgarasını kur*. A real navigation mesh (floors over
  floors, slopes, a funnel) is a separate piece of work for the game that needs one.
- **Breaking: `BoneAttachment::target_entity`.** The skeleton an attachment follows is the nearest
  ancestor carrying one (`systems::bone_attachment_skeleton`), which the placement already required
  it to be under. A stored handle is a run's: after the editor's ▶ or a scene load, which spawn the
  entities again under new ids, a sword saved on a model followed the model's old id — measured,
  `Entity(3)` in a world where the model was `Entity(0)` — and was never placed. The inspector shows
  the model it follows instead of an id to type.
- **Breaking: `Breakable::piece_prefab`.** Its documentation said "metadata only — the built-in path
  always spawns procedural chunks and never consults this", and nothing ever did.

What nothing called, found by cargo 1.100's lints, by deleting every unconditional `#[allow(dead_code)]` and
asking the compiler, and by reading the list of public items the workspace never names.

- **`gpu_fluid::fluid_tests`: a CPU SPH solver that only its own tests used,** and 38 tests of it. It was a
  port of a C++ reference (`fluid_system.h`, `test_fluid_physics.cpp`) that the GPU solver never was compared
  with, so its tests checked the port against itself. One of them, `test_performance_10k_particles`, ran the
  O(n²) solver on 10,000 particles: 6 s alone and 30–54 s on a loaded machine, against a 30 s ceiling. It was
  why `scripts/test-parallel.py` had a list of tests to run alone, which goes with it. The four tests that
  checked the GPU structs' sizes are compile-time assertions now (see Changed).
- **Unused dependencies:** `getrandom` 0.2 from `gizmo-math` (nothing else in the graph uses 0.2), `wide`
  (and with it `safe_arch`) and `crossbeam-queue` from `gizmo-physics-rigid`, `pollster` from `gizmo-physics-soft` (the
  `gpu_physics` feature enabled it and nothing called it; the implicit `pollster` feature goes too),
  `gizmo-scene` from `gizmo-editor`, `pollster` from `gizmo-renderer`'s normal dependencies (only its tests
  call it, and it was a dev-dependency as well), and `uuid` from `gizmo-core`, which never named it (on wasm it also
  turned on `uuid`'s `js` feature, which `gizmo-renderer`, the one crate that makes v4 ids, asks for itself).
  Also `rand` from `gizmo-studio`; `icu_provider` from `gizmo-app` (it turned on `sync`, which nothing needs:
  `plural_form` builds its `PluralRules` per call and keeps none), and on wasm its `js-sys`; `web-time` from
  `gizmo-renderer`'s wasm table; and from the hosts, `pollster` from `demo`, the three physics/math crates
  from `server`, and `gizmo-core`, `gizmo-math`, `pollster` and `winit` from `cradle`, none of them named in
  the package's sources.
- **Finding them.** Cargo's lint does not report a dependency that is also in the graph through another
  one (it can be there to pin a version or turn on a feature), and it only speaks when rustc actually runs:
  an unused dependency added to a crate cargo has already built leaves the crate fresh and says nothing.
  So the list above also came from reading each member's normal dependencies against its sources, and
  every removal was checked by building native, the wasm builds CI makes, and the Android target's
  manifests by hand. What stays without a source reference is there for a feature, and says so:
  `getrandom`'s `wasm_js` lines and the Android hosts' `tracing` with `log`.
- **`ChunkEntity`,** a component nothing attached or read. Its doc said unloading the chunk despawns the
  entity, but the streamer only ever knew a chunk's entities from `ChunkManager::register_entity`.
- **`AssetManager::create_gizmo_arrow`,** a translate-gizmo arrow mesh nothing drew: the editor's gizmos come
  from `transform-gizmo-egui`.
- **`gizmo_editor::theme::UNIMPLEMENTED_SYSTEM_RULES: () = ()`,** a public constant with no value that existed
  to carry a doc comment. The four egui limits it listed are in the `theme` module docs.
- Private and crate-private: `ArchetypeIndex::{get_or_create_archetype, on_despawn, entity_archetype_id}`
  (despawn and the add/remove transitions update the index themselves), the vehicle's `apply_force_central`,
  and `AsyncAssetLoader`'s result sender on native, where the worker owns it.

### Fixed

- **A contact warm-starts from its nearest old point, not the first one within 2 cm.** The
  warm start carried each new contact the impulse of the first point of the last substep within
  its 2 cm tolerance. A box's corners are further apart than that; a coin's four points are 17 mm
  apart, and whenever the narrow phase listed them in another order a point took its neighbour's
  impulse. The torque left over grew every step: a square stack of three coins rocked at
  0.16 rad/s, five at 0.3, and none slept. Now they sleep in 14 frames, and of twenty random stacks
  of five 20 stand at 240 Hz (9 asleep, none before) and 7 at 60 Hz (none before).
- **A body deep in a contact sleeps once it stops moving.** A contact more than a millimetre past
  the slop kept its bodies awake as still being pushed out (`DIGGING`, earlier the same day). At the
  bottom of a pile of 64 boxes one box stood still 8 mm into the box above it, the soft contact's
  sag under their weight, and kept its whole island awake for good. Such a body now counts as
  pushed out only while it moves — by its velocity, or by what the solve's position correction
  moves it — faster than a millimetre a second.
- **A coin lies on a coin along a patch, and a stack of them stands.** Two round shapes had no
  face between them: the narrow phase clipped a patch only to a box's or a hull's face, and two
  cylinders (or a cylinder and a cone or a capsule) touched at EPA's one point, in the middle of
  their overlap. A coin stacked on another tipped on it: of twenty stacks of five 3 mm coins at
  240 Hz none stood, the top coin ending at half its height. A cylinder's or a cone's flat end is
  now a reference face too (eight points of its rim), and the other's feature is clipped to it;
  nineteen of the twenty stand. The lens two discs overlap in, worked out exactly, was tried as
  the patch and stood five. What is left is the solver's: at 60 Hz the stacks still sink into each
  other under their own weight, and none of them sleeps (`docs/ENGINE.md` §3).
- **A body thinner than the slop rests on what it lands on, not in it.** The solver's slop (5 mm)
  is how deep a contact rests without being pushed out, and a 2 mm coin spun onto the floor met it
  2 mm deep in one substep, rested there as within the slop, and fell asleep wholly inside the
  floor; of 200 such coins 86 ended more than half their thickness in. A pair's slop is now the
  thinner body's — a quarter of its half thickness where that is less than the solver's
  (`ContactManifold::slop`, set by the pipeline; the solver takes the smaller of it and its own) —
  in how deep its points rest and in where a fast pair is found to meet. None of the 200 now rests
  more than 30 % of its thickness in at 240 Hz. Bodies at least 4 cm thick are unchanged. The hold
  after the solve keeps the solver's slop: at 60 Hz the soft contact leaves a rocking coin a
  millimetre in at a substep's end, and held back from that at the coin's own slop, with its
  velocity untouched, it began every substep the same and stood frozen, tilted.
- **A body still being pushed out of something does not fall asleep.** A contact deeper than the
  slop is taken out by the solve's soft bias, slowly; a body doing that is not at rest, however
  slowly it moves. A 40 cm box landed on a corner 10 mm in was pushed out at under the sleep
  threshold's 0.05 rad/s, fell asleep part way and stayed 1.2° over for good; a 1.6 cm die, 3.3°.
  Its bodies' sleep counters start again on any substep with a contact more than a millimetre past
  the slop (`DIGGING`). Of 300 dice thrown at each of four sizes, the worst rest is now the half
  millimetre of `resting_level`'s threshold across the die: 0.003 rad for 40 cm, 0.05 for 1.6 cm, and
  the faces come up fairly (χ² under the 5 % line at every size).
- **A turning body follows Euler's equations.** The integrator kept a body's angular velocity as
  it was given when nothing pushed it, where what is kept is its angular *momentum*: a body turning
  about anything but a principal axis changes its `ω` as it turns. A box spun 1 % off its
  intermediate axis turned on unchanged for ever, where it flips over and back (here at 2.5 s and
  6.4 s — the Dzhanibekov effect), and a spinning capsule never precessed. `ω` is now stepped by the
  implicit midpoint rule in the body's frame, which keeps the energy and `|L|` exactly: the flips
  come within 6 % of a fine Runge–Kutta solution of Euler's equations at 60 Hz and 3 % at 240 Hz.
  Measured beside it: Bullet's one-step implicit form lost 19 % of the energy in ten seconds at
  60 Hz, carrying `L` across each turn gained 250 %. A cube, a ball and a spin about a principal axis
  are bit for bit as they were; a body with a locked rotation axis is the locks'.
  `tests/euler_equations.rs`.
- **The turning hold neither ratchets nor freezes, and looks along the way when its turn finds
  nothing.** It let a body sink a slop past wherever it started, every substep — a box sliding up a
  hill ended inside it — and, held instead at most a slop deep, a capsule starting 9 mm into the face
  it slid along was held where it started every substep and never moved on. It holds at the deeper
  of where it started and a slop now. A 5 cm capsule at 376 m/s passed a mesh's surface between two
  of the turn's (at most 64) looks, so where the turn finds nothing the moving hold follows the way
  face by face, and the narrow phase looks at the end pose. Of 2000 seeded spinning shots at a
  hill, 2 ended inside it before; 1 does, at 270 rad/s (ENGINE §3).

- **`World::compact` gives back the entity locations of entities long gone.** The list is indexed
  by entity id at 8 bytes an id and only grew, so a world that once held a million entities kept
  8 MB for them however few it held after. `compact` now cuts it past its last valid slot, as it
  already did the sparse sets' reverse index. What made that unsafe before — 29 places indexing the
  list bare, which would panic past the cut where they used to read an invalid slot — is gone: every
  read and write goes through accessors to which a slot past the end and an invalid slot are the
  same.
- **A planar body stays in its plane through a bounce and a hold.** A speculative contact's bounce is
  added after position integration, after the axis locks were enforced, and it was added unmasked;
  the hold after the solve (`hold_set_going`) moved a body along the normal it was held at, out of the
  plane too. A planar box bounced off a ramp tilted out of its plane stepped 2.7 cm off it at 60 Hz.
  Both are masked by the locks now. And a broken planar body's pieces were made moving across its
  plane — their outward kick, and a part's `v + ω×r` with `ω` as the solve left it about a locked
  axis, given before their locks could act: a piece came out at 1.8 m/s across the plane and was
  stopped only by the next step's integration, so on macOS's arm64, where the lander of
  `fracture_in_play` broke on the test's last frame, CI went red. A piece's velocity is masked by its
  locks as it is made. And what CI was red with was a third such writer: the contact solve's
  velocity, written back unmasked and masked only by the next position integration, which a body
  falling asleep on that substep does not get — a planar box went to sleep on a ramp tilted out of
  its plane with 2.2 cm/s across it. The write-back is masked by the body's locks now.
- **A sound plays whole, at its own rate, from its first sample.** rodio builds a player's rate
  converter when the player is connected to its mixer, from what its queue holds then — its empty
  start, which reads as 48 kHz — and the sound appended after was converted at that rate for the
  queue's first span. A 400-sample sound at 8 kHz on an 8 kHz output played 86 samples late and as 66;
  on a 44.1 kHz device the first ~512 samples of every sound would have played 9 % slow. A player is
  now connected to its bus once its sound is in it and its queue is on the sound. Spatial sounds are a
  player with rodio's `Spatial` stage in front, as `SpatialPlayer` built them, since that type can
  only be made connected.
- **A box let go off level rests flat.** Between zero and the solver's slop (5 mm) a contact had no
  bias and held what rested on it at whatever depth it was, so a body could come to rest on points at
  different depths and stay: a 10 cm box let go 0.006 rad off level fell asleep 2.2° over on every
  floor at 60 Hz, one edge 3–5 mm into the floor and the other on it. In the TGS solve a point more
  than half a millimetre shallower than its manifold's deepest — a speculative one too — may now sink
  to it (`resting_level`), and gravity alone takes it there: the box comes down flat at the depth it
  already rests at, and a manifold all at one depth (a stack built at exact contact) is not moved.
  Letting every point sink to the slop, as Box2D does, rests everything flat 5 mm lower, and toppled
  every tower built at exact contact here. `a_box_let_go_off_level_rests_flat`.
- **A fast body that strikes off its centre lands as a rigid impact does.** A pair closing faster
  than its size allows, whose contacts where it met did not pass through the moving body's centre,
  took one speculative contact at that centre: it stopped the centre and turned nothing. At 60 Hz a
  box dropped at 60 m/s on its corner came back straight up, without the 77 rad/s and the slide the
  corner's impact gives it; a capsule landing end first did at every rate where the pair was fast.
  Now such a body is held where it meets (`hold_set_going`) with the velocity it has, and the impact
  is solved in the next substep on the points it has there. The box's first impact is the rigid one
  to 1 % (`J = K⁻¹·(−v)` at the corner), the capsule's the same at 60, 240 and 960 Hz. A jointed body
  is not held — a joint's body moves with what it is jointed to — and keeps the speculative contact.
  `tests/turning_impacts.rs`.
- **A body turning fast is followed along its turn.** What an impact set turning was looked at only
  where the substep ended: a box turned 1.3 rad into the ground in one substep, and a rod turning
  200 rad/s over a plate never touched it. A body whose turn sweeps its shape further than it may
  travel (`spins_fast`) is now put in the broad phase as the ball it turns in, its pair's contacts are
  taken where its turn first meets the other (`turning_contacts`), and the hold follows it along its
  turn as well as its way, holding it turned as it was there (`held_turning`; position integration's
  turn is `integrator::turn`). A fast pair with contacts, or one with a fast-turning body, is looked at
  by the hold after the solve however its contacts were found. Of 400 spinning boxes and capsules shot
  at a hill of a mesh and a height field, 6 ended inside it; none does.
- **A touching patch carries the points about to touch.** A patch was what touched, to a tenth of a
  millimetre, so a cylinder landing 0.001 rad off level was struck on one end alone and turned 3 rad/s.
  Box clipping, a shape on a triangle's face, a box on a plane and a shape's feature on a plane now
  keep the points within 1 cm in front of the other surface, at their separation as a negative depth
  (`SPECULATIVE_MARGIN`), as Box2D's manifolds do. The manifold's deepest point still touches: a
  patch with nothing of it touching is no patch (`touching_patch`), and the pair keeps GJK/EPA's
  point — a capsule's end over a box's edge had its overlap replaced by points 3 mm in front of the
  box, which a seeded proptest found on Windows CI after the change went in.
- **A patch's four contacts span its corners.** The reduction to four started from the deepest point,
  and on a flat patch, all one depth, that was the rounding's choice: of a box where six mesh triangles
  meet, a point on a triangle's edge inside the face, and the box stood on three corners and the middle
  of an edge. It starts from the farthest of the points as deep as the deepest, and of quadrilaterals as
  large it keeps the one centred on the patch (a hexagon's rectangle, not its kite).
- **A fast impact flat on a face is one contact, under the centre of mass** (`face_impact`), when the
  points lie along one normal at one depth, close alike, and the other body does not move: the rigid
  impact turns nothing, and the solve's sweep over the patch left 0.009–0.03 rad/s of its order.
- **The contacts of a fast pair are where it meets this substep, or none.** A ball rolling fast on a
  floor closes on it by gravity alone; its contact where the substep ended, brought back, was a third
  of a metre ahead of it at 60 Hz. And every point that closes on the way is kept: looked at a slop
  ahead, each closed by exactly the slop, and which survived was the rounding's.
- **A held body is held a millimetre short of what it reached** (`HOLD_SKIN`). Held exactly on a mesh,
  a ball shot onto a roof's ridge at 60 m/s touched it and overlapped it not at all, and the next
  substep found nothing and let it through.

- **A sound starts as it was asked, from its first sample.** A sound was appended to its player
  first and had its volume, bus and environment written after, so its first buffer could be at full
  volume, on the default bus, and dry under water. A scene's `AudioSource` was started at unity on
  the default bus and then moved, and `crossfade` started its new track loud before setting its fade
  to zero. Now `AudioManager::play_with` / `play_3d_with` take `PlayOptions` (bus, loop, volume,
  pitch, reach), and the sound is routed and priced before it reaches the device. The scene's
  sources and `crossfade` start that way.
- **A bus can be outside the listener's environment** (`Mixer::set_bus_dry`): its sounds get no
  underwater muffle (level or low-pass) and no reverb, so a menu's music stays as it was mixed while
  the camera dives. Before this the muffle reached every bus. The muffle's corner and a reverb switch
  are per sound for it. The tests pull the mix of a manager built without a device.

- **A proptest test no longer goes red by chance.** proptest's float range sampler checks, in debug
  builds, how far its first split overshoots `low`, and it compared that overshoot with a step that
  is negative whenever `|low| < |high|`. In 10⁹ samples of `0.2f32..3.0` it panicked 71 times. That
  is rare per sample, but our tests have 37 such ranges, and a Windows run of PR #27 went red in
  `box_box_collision_is_symmetric` with nothing wrong in the narrowphase. Reported upstream
  (proptest-rs/proptest#683) and fixed there (#684). The workspace takes that fix through
  `[patch.crates-io]`, pinned by rev on 1.12.0, until a release carries it; `deny.toml` allows that
  one git source. Dev-dependency only.

- **A shape cast does not go through a thin turned target.** It marched along its way in steps of half
  the thinner shape, by the two's world bounds — as thick for a turned plate as it is wide — and no
  shorter than a 512th of the sweep: a 2 cm plate swept face on at a 2 cm wall, both turned, went
  through in 37 casts of 50 at 17° and 43 at 45°. It now asks the path, as the simulation's speculative
  contacts do, so whatever the target and however long the sweep it stops where the two meet, and
  its `normal` is the one they meet on. `confirm_triggers` sweeps by the same.

- **A body an impact sets going is not carried through what it was not known to be heading for.**
  The narrow phase looks where bodies are going, and one standing still is going nowhere: struck, the
  solve gave it the striker's speed and it travelled on it in the same substep, past neighbours it
  had no contact with. At 60 Hz a ball struck at 160 m/s went through a 4 cm wall it stood in front
  of (at 120 Hz, at 320), a row of touching balls struck at 320 ended with two in one place, and
  below that they went most of the way through each other. After the solve, each body that
  travelled fast is now looked at against every solid it reached and the solve had no contact of —
  and against a mesh, field or compound face by face, whether or not it had one of them — and held
  at what it reached, its speed kept for the contact the next substep has
  (`PhysicsWorld::hold_set_going`); what was solved against a held body is looked at again. A row
  keeps its order at any rate up to 640 m/s, 240 Hz's cradle included, with its momentum and no
  energy made (`tests/struck.rs`, `tests/fast_bodies.rs`). Only a substep with a fast body pays.
- **A fast body that passes by something is not touched by it, and one that does not is not missed.**
  A speculative contact was made from where a pair was: closing along the axis between them fast
  enough to meet within the substep. A ball flying past a box closes on its near corner until it
  is beside it, so it was stopped there and bounced off what it never reached — at 60 Hz a 0.1 m
  ball at 20 m/s off a 0.6 m crate it was to pass 10 cm clear of; at 240 Hz any faster than 48 m/s.
  A mesh or height field answered for the triangle a body was over, not the one its path ran into:
  of 600 level shots at a 3 m hill, 22 % ended inside a mesh of it at 240 Hz and 60 % at 60, 9 % and
  45 % a field of it. And between two faces that fold away from each other by less than 5° it
  answered with neither: of 2000 balls dropped on a rolling mesh at 60 m/s, 36 fell through at 60 Hz
  and 2 at 240. All now ask the path (`Gjk::conservative_advancement`): the contact is where the two
  meet, on the normal they meet on — a rounded shape's taken where it touches, an edge's where it
  lies between its two faces — or there is none. With the change above no ball ends inside the
  hill or the mesh at either rate, and of 48000 shots at turned walls, boxes and meshes, none goes
  through; a box or capsule struck into a fast spin still can end in the hill, up to 5 of 600 at
  60 Hz and 1 at 240 (`tests/passing_by.rs`, `tests/angled_shots.rs`, `tests/struck.rs`).

- **A fast ball landing on a ramp leaves it rolling too.** A pair closing too fast for discrete
  detection landed on a speculative contact at the moving body's centre: no lever arm, so the
  impact's friction took the slide out with no spin — a ball dropped 30 m onto a 30° ramp at 60 Hz
  stopped dead along it, where rolling keeps 5/7 of the speed (8.5 m/s). It now lands on the
  contacts where the pair meets (`met_contacts`, from the gap the new `Gjk::speculative_meeting`
  returns beside the contact), brought back as `near_contacts` brings its points — when their
  normals pass through each moving body's centre of mass, a ball's always. Off the centre a fast
  pair's substep is far too long for the solve's linear account of a turn: a 5 cm capsule at
  923 m/s, struck end first, met its contact's limit by 9000 rad/s of spin and went through the
  wall. Those keep the centre's contact, which stops the centre. Fast landings onto 10–30° from 30
  and 60 m now leave at 60 Hz as at 240, within 3 % of rolling (`tests/landing.rs`); no seeded shot
  goes through a wall (`tests/angled_shots.rs`, 24000 swept).

- **A ball landing on a ramp leaves it rolling, at a coarse rate too.** The contacts a substep's
  motion closes before the pair touches (`near_contacts`) were taken where the substep's end has the
  pair, and deep there a point says nothing about where the two meet: a ball dropped 9.9 m onto a
  30° ramp at 60 Hz ended the substep with its centre 7.5 cm inside, the narrow phase put the point
  on the ramp's face, and brought back with the ball it sat above the ball's centre — the friction of
  the landing spun the ball the wrong way (−53 rad/s, its underside slipping at 9.5 m/s). Where the
  deepest point is deeper than the solver's slop, the pair is now tested again just past where it
  meets, and its points brought back from there. Landings onto 5–45° from 3–30 m leave within 2–3 %
  of the 5/7 a solid ball keeps rolling, at 60 Hz as at 240 (`tests/landing.rs`); before, 10° from
  3 m at 60 Hz left at 0.54 m/s of 0.91, and 30° from 30 m at 240 Hz at 6.1 of 8.5.

- **A CCD body has the friction of its impacts.** An island holding a CCD body was solved on the
  split-impulse path instead of TGS-soft, whose bounce pass gives a speculative contact its normal
  impulse and no friction: a CCD ball landing on a ramp kept all its speed along it and no spin,
  where one without CCD leaves turning. The reason for the gate was a 1753 m/s bullet TGS let
  through a 0.59 m wall (2026-08-18); that was the narrow phase — GJK's distance and the fast-pair
  thickness, both fixed above — and on TGS every tunnelling test now holds, the 6000-shot sweep
  included. So a CCD island is solved like any other, and lands, bounces and turns as a plain one
  does (`tests/ccd_landings.rs`). With it, a CCD body no longer takes a second, speculative contact
  at its centre for a pair whose motion `near_contacts` has already answered: on TGS its friction
  held a ball rolling beside a wall (`ccd_touching.rs`). `RigidBody::with_ccd` now says what CCD
  adds over what every body gets.

- **A fast body shot at a turned wall no longer passes through it.** Whether a pair is too fast for
  discrete detection — so it takes a speculative contact — is judged against the two shapes'
  thickness, and that was the smallest half-extent of each shape's world bounds: a wall turned a
  few degrees has bounds as thick as it is wide, so a body shot at it was judged slow, was found
  only overlapping past the wall's middle, and was pushed out of the far side. Of 6000 seeded shots
  per rate (a sphere, a box or a capsule at 50–3000 m/s, at a wall 4–80 cm thick tilted up to 35°),
  26 % went through at 60 Hz and 49 % at 240 Hz without CCD, 0.3 % and 0.7 % with it. The thickness
  is now the shape's own, the same however it is turned (`ColliderShape::half_thickness`: exact for
  a sphere, box, capsule and cylinder, an inscribed sphere for a cone or hull), for the broad phase's
  sweep (`moves_fast`) as for the pair (`closes_fast`), and none goes through
  (`tests/angled_shots.rs`).

- **A CCD body lands and bounces as one without CCD does.** Besides its speculative contacts,
  every fast CCD body was swept, centre only, against each static or sleeping collider's bounding
  box and stopped a centimetre short of the box with its velocity into it removed — a backstop for
  when GJK's distance degenerated against thin geometry, which it no longer does (the fix above).
  The box was the wrong question: a ball dropped onto a ramp tilted 30° stopped in mid-air 5 m over
  it, at the top of the ramp's box; and a ball landing on a floor, which its speculative contact
  lets close the gap exactly, was stopped again at the box's face whenever rounding put the end of
  its travel on it, its velocity zeroed under the bounce already worked out for it — dropped 10 m at
  60 Hz it left at 17.2 m/s where it came in at 13.6, and rose to 14.8 m. The backstop is gone for
  dynamic bodies: their speculative contacts hold every tunnelling test without it. A fast
  kinematic CCD body, which no impulse can stop, is still held at static surfaces, now by the
  speculative contact from where it started its substep (`PhysicsWorld::kinematic_ccd_step`): what it
  moved past it is taken back along the contact's normal, so it slides on along a wall, and it
  passes through a static box's bounds untouched when it misses the box. `tests/ccd_landings.rs`.

- **GJK's distance is exact between separated shapes.** It was centimetres off whenever the
  Minkowski difference had a large flat side — a ball or a box near a big box — and it gave the gap
  every speculative contact takes, so a CCD body could be stopped well short of what it was falling
  onto, or not stopped in time:
  - the tetrahedron step went to the first face whose winding pointed at the origin, assuming
    every face wound outwards, which the order the vertices arrive in does not give: a 0.1 m ball
    3.6 cm over a 1 m box measured 5.8 cm. It now takes the closest of the four faces, and the
    origin is inside only for a tetrahedron with a volume and the origin behind every face (a new
    support point in an old face's plane, which a box face gives every time, made the side test
    rounding noise);
  - inside a face the closest point came from barycentrics, differences of products of the edges'
    dot products, which on a 16 m sliver cancel to a point millimetres off the plane: the
    direction tipped, the next support came from a corner 11 m to the side, and the search
    stopped 1.5 mm short. It is now the plane's foot along the normal;
  - a rounded support against a large face converges only linearly, and in `f32` stops short
    (0.33 mm on a capsule by a 16 m box). The new `Gjk::shape_distance` hands a sphere to GJK as
    its centre and a capsule as its segment and takes the radii off after, as Box2D, Bullet and
    Jolt do; speculative contacts and `Gjk::conservative_advancement` use it.
  Measured against shapes moved along GJK's axis until they overlap: 16 mm or more off before, for
  every shape, boxes included; under 0.1 mm now. Property tests over 2000 seeded boxes from 5 cm to
  40 m each (`gjk::tests::the_distance_from_*_to_a_box_is_exact`: a sphere, a capsule, a box, and
  a ball given whole) hold it to 0.2 mm, and catch each of the three faults alone.

- **A speculative contact no longer reports a meeting that does not happen.** A pair found only by
  one — near and closing this substep — has not touched yet, and something else may stop it first,
  but it fired `Started` (and later `Ended`) at once. A CCD ball landing on a floor fired both on the
  kill-zone trigger 2 cm under it, which it never entered, and a collision `Started` with a body
  under the floor it never reached. Now each cache entry knows whether its pair has touched
  (`CachedPair::touched`): a solid pair when a contact reaches zero depth or the solve leans on a
  speculative one, a trigger when overlapped or when the substep's motion — known after the solve —
  sweeps into it (`PhysicsWorld::confirm_triggers`, the narrow phase's overlap test marched along
  it). `Started` goes out when it becomes true, `Ended` only for a pair that touched. A ball
  through a 10 cm trigger at up to 160 m/s at 60 Hz still enters and leaves it once
  (`tests/speculative_events.rs`).

- **A shape resting on a floor rests on what lies along it, not on one point.** GJK/EPA gives one
  contact point a step, and a triangle mesh or a heightfield is tested a triangle at a time. A box
  inside one mesh triangle had a single support, two across an edge; a cylinder, a cone, a lying
  capsule and a convex hull had one on a plane too. At 60 Hz they rocked on it and sank — a 10 cm
  box, a cylinder and a lying capsule fell through a mesh floor, a hull sank 7 cm into a plane, a
  cylinder 10–14 cm into a box. The 240 Hz default's step had hidden it. Now what faces the floor
  (`support_feature`: a face, a flat end's rim, a line down the side) is the contact patch:
  - on a plane, every point of it below the plane, with the deepest;
  - on a mesh or heightfield triangle, clipped to the triangle (`clip_on_triangle`);
  - against a box or a hull, clipped to its face (`clip_polyhedra`, which took only two
    polyhedra).

  The four points a patch keeps are chosen by area (Bullet's `calcArea4Points`), not by distance:
  a hexagonal hull kept half its base and tipped 2° onto the open side. Every shape tested — box,
  hull, standing and lying cylinder, lying capsule, cone — rests within 3 mm of its height and
  sleeps on a plane, a mesh, a heightfield and a box, at 60 and 240 Hz
  (`tests/resting_on_surfaces.rs`).
- **A ball on a mesh or a heightfield stays where it lands, and a lying cylinder there stops.** Both
  were older than the patches above. On a triangle's face, a shape that touches at a point now
  touches at its deepest point: EPA's point was up to 1.6 mm off to the side, the normal pushed
  there turned the ball, and it rolled away and never slept. A patch on a triangle now takes the
  face's normal exactly: EPA's was up to 2° off it, and a lying cylinder with one end on a
  triangle's edge rolled off at 4.5 mm/s. `terrain_contact` and the patch read one threshold for
  "on the face" (`ON_THE_FACE`); they had two, and contacts between them kept EPA's normal. A
  shape EPA finds touching keeps its contact when its deepest point is a rounding error above the
  plane (`TOUCHING`, 0.1 mm): dropped, it left a CCD ball on terrain only a speculative contact,
  which has no friction (`tests/ccd_resting.rs` caught it).

- **A body a joint holds and contacts touch is solved against both at once.** A substep solved
  every contact island to the end and then every joint, each blind to the other. A box or a ball
  resting on a hinged seesaw shook at 5–6 cm/s, whatever the masses, and neither ever slept. Now:
  - joints are edges of the contact islands (`IslandManager::build_islands_with_joints`);
  - an island's joints are swept inside its contact solve, before each contact sweep;
  - in the relax sweeps their rigid rows drop their bias as the contacts do, with the joints'
    bodies in the solve's position integration.

  The seesaw comes to rest and sleeps (`joints_with_contacts.rs`, red on the code before), and
  `test_car_simulation`'s hinged wheels run straight with the relax sweeps (1.5 m off course
  without them). A joint no contact reaches keeps the free pass, and the contact-only stress hash
  is unchanged.

  `kopru`, measured again on it:
  - its cliffs' tops are flush with the deck's face. They sat a beam's thickness below it, and the
    ball met that 12 cm step at 6 m/s and tore an anchor;
  - its break force is 45 kN, 1.5 × the heaviest static load. That load is the flat deck's 30.4 kN
    with the ball at rest in its middle, against the old 30 kN that the loose joints had allowed.
- **A joint's anchor is held as one point, and a pendulum swings at its period.** The point
  constraint that hinges, ball sockets and fixed joints share was three rows along x, y and z,
  each solved alone. Through the rotation an anchor's lever gives a body they are coupled, by
  `m·L²/I`, and where the lever is long against the inertia they did not converge:
  - a 4 cm bob on a 0.34 m string swung 0.12 % slow and lost 0.6 % of its amplitude in 30 s;
  - a 4 mm one swung 33 % slow and lost half its amplitude;
  - on a 1 m string, 324 % slow.

  More iterations or a stiffer joint changed little. The three are one 3×3 block now
  (`JointSolver::apply_point_constraint`), and every one of those pendulums is within 0.01 % of
  its period with its amplitude kept. `pendulum.rs` is red on the code before.
  `golden_hinge_pendulum_swing` and its Baumgarte twin are re-blessed: their arm error, the file's
  sharpest instrument, fell 77 % and 65 %.
- **A box a kinematic body pushes stays awake, and the game sees where it is.** An island's sleep
  read only its dynamic members' counters, and a kinematic one has none. So an island of a sleeping
  box and the kinematic paddle pushing it was all-eligible while the paddle woke the box: the box
  was woken and put straight back to sleep in the same substep, with a fresh velocity and no count.
  The ECS mirror was never told. A release build drew the box a step behind its physics, and a
  debug build panicked in the step's own check ("neither brought over nor written back"). An
  island with anything moving in it no longer sleeps.
  `a_kinematic_push_keeps_the_box_it_pushes_awake_and_in_step`.
- **A change of gravity wakes what slept under the old one.** A sleeping body is not integrated,
  so a game that turned gravity over left every settled body lying on the floor, asleep, until
  something touched it. `PhysicsWorld::step` now wakes every sleeping dynamic body when
  `integrator.gravity` differs from the gravity of its last step.
  `a_change_of_gravity_wakes_what_slept_under_the_old_one`.
- **A body breaks into pieces that weigh what it did.** Each piece of a broken body weighed its
  volume times its material's density, a relative scale with water at about 1, so a 600 kg crate
  broke into ten pieces weighing 1.0 together and its momentum went with the mass. A body with a
  mass of its own now shares it by volume between its pieces and the parts it lets go of. A
  breakable with none (a pane, a wall) keeps the density.
  `a_body_breaks_into_pieces_that_weigh_what_it_did` is red on the code before.
- **A convex hull's volume is its own, and a compound's is its parts'.** `Collider::volume` read
  both as half their local AABB: a box-shaped hull half its volume, which is half its water
  displaced, and the wrong share of a compound body's mass for its neighbours. The ten hull pieces
  of a broken 1 m³ crate read 1.126 m³ between them. A hull's volume now comes exactly from its
  faces (zero for a flat one), a compound's is the sum of its parts', and mesh and heightfield keep
  their documented approximation. `a_hulls_and_a_compounds_volume_is_their_own`.
- **Rolling friction is the textbook coefficient, whatever the ball's size.** Behavioural. The
  solver bounded the resisting torque by `rolling_friction · N`, a force spent as a torque with no
  radius, as though every ball were a metre across. The resistance went as `1/r`:
  - a billiard ball (28.6 mm) was braked 35 times harder than its coefficient said: its spin died
    at once, and it slid to a halt at the sliding friction's `μ·g`, so a break's sixteen balls
    were all still in 2.9 s;
  - the 0.5 m spheres of `tests/rolling_and_settling.rs` were braked twice as hard, which is the
    "about 1.5× `c·g`" its table recorded.

  The torque now goes through the contact's lever (`rolling_lever`, the rolling body's radius), so
  a rolling sphere slows at `c·g / 1.4` plus the damping's floor. The table was re-measured by a
  new ignored test (`the_coefficient_table`): a pile now settles at 0.1 where it did at 0.05.
  - **A value tuned for a ball of radius `r` is `value / r` now:** `golf` and `ccd_resting` go
    from 0.08 to 0.4, `robot` to 0.44, and each plays as it did.
  - `a_rolling_balls_slowdown_does_not_depend_on_its_size` is red on the code before.
- **A ball dropped straight onto a floor bounces straight and rests where it fell.** A sphere's
  contact with a box, a hull, a cylinder or any other convex shape came from GJK/EPA, whose point
  and normal are estimates. For a ball resting on a box's top the point sat 2.7 mm off the centre
  and the normal was tilted 4·10⁻⁵ rad; swapping the pair did not even mirror it. Every bounce
  spun the ball, and a 0.25 m ball dropped from 3 m rolled 0.82 m away diagonally (1.54 m for a
  0.5 m ball, 0.49 m on a cylinder's face).
  - `NarrowPhase::sphere_box` is exact: the box's closest point to the centre, or out through the
    nearest face when the centre is inside.
  - `NarrowPhase::sphere_convex` answers every other convex shape from the centre's closest point
    by GJK's distance while the centre is outside, and EPA when it is inside.

  Behavioural for anything round; `headless_stress_test` (boxes) is unchanged. `cam`'s gallery got
  walls: its pieces now take other paths, and one left the unwalled floor.
  `gizmo-physics-core/tests/sphere_contacts.rs` and `gizmo-physics-rigid/tests/ball_drop.rs` are
  red on the code before.
- **A child with a body of its own is not part of its parent's compound.** The compound walk took
  every collider under a body, a child's own body included, at its moving pose. Measured: a ball
  parented under a platform overlapped its own copy in the platform's shape, was flung 17 m
  sideways, and fell through the platform for good. A child body and everything under it are now
  left to it. `a_child_with_a_body_of_its_own_is_not_its_parents_part`. Where such a body is drawn
  is still not where it is simulated under a moved parent: ENGINE.md §3's seventh item.
- **A broken body lets go of its parts where it held them.** A break despawned the body alone,
  and despawning a parent unparents its children. So a lander's leg, a child collider and part of
  its compound, became static geometry at its local position read as a world one: beside the
  world's origin, half in the ground. A mesh under the body stayed where the body had stood. Now,
  on a break by impact or by blast (`release_parts`):
  - each solid child collider becomes a body of its own, at its world pose and with the
    velocity that point of the body had (`v + ω × r`);
  - its shape is at the scale it had there, and it ages as the body's debris (`Debris` with no
    cell: drawn by its own mesh, if it has one);
  - triggers and visuals under the body go with it;
  - a child with a body of its own lives on.
- **What breaks in a plane breaks in it.** A broken body's debris and its released parts keep its
  axis locks (`RigidBody::planar_xy`, every side-on game). They were spawned free; in `inis` a
  lander's legs ended 1.7 m off the plane.

  `fracture_in_play.rs` gains three tests, each red on the code before: a lander's leg let go of
  where it was held, a planar body's pieces in its slab, and a blast's break letting go of a lid.
- **The depth glass reads before a frame copies what is behind it is the far plane, as it said.**
  `SceneState::behind_depth_fallback` claimed to be "a texel at the far plane: nothing behind,
  which `behind_distance` reads as sky". It was a texture left as made, and a texture starts
  zeroed: 0.0 is the near plane, so a glass draw over it would have read its volume as the
  distance back to the camera. No draw reaches it today, since a frame with glass builds the real
  surface first. It is cleared to 1.0 by a pass, because WebGPU writes no buffer into a
  `Depth32Float`. `build_scene_pipelines` takes the queue for that (behavioural for a caller).
  `the_glass_depth_fallback_is_the_far_plane` reads the texel back: 0.0 on the old code.
  `test_gpu::headless_native_device` now asks for the renderer's native features as well as its
  limits; without line polygons the scene's wireframe pipeline could not be built on it.
- **The GPU bodies build on Windows.** `physics_compute.wgsl`'s `integrate` set a slab normal with
  `n1[a] = -1.0` inside its three-axis loop: a write to a vector component through a run-time
  index. D3D's FXC cannot address that, so it unrolls the loop. Under wgpu's loop bounding on
  D3D12 it cannot prove the loop ends, and fails (X3511). So `GpuPhysicsSystem::new`, and with it
  `Renderer::enable_gpu_physics`, failed validation on every Windows machine. Found by the first
  test that built the system, `the_collider_overlay_runs_on_its_flags_alone`, on CI's Windows
  runner. The normal is built from `axis_unit(a)` now, bit for bit the same.
  `shader_contract::no_shader_writes_a_local_vector_component_through_a_runtime_index` walks every
  shader's naga IR for such a write. It is red with the old line put back.
- **The forward-only render path's plain tests are run and linted, in CI too.** The recipe in use
  ran only the `#[ignore]`d GPU tests, and the wasm and
  Android lints see no test target. Run for the first time on 2026-11-23, the path's
  `gizmo-engine --lib` had five red tests:
  - a CPU test that took the desktop's four sun cascades for granted panicked; the path draws one
    (`csm::CASCADES_DRAWN`), and the test now asks it;
  - four effect tests failed on effects the path does not have: SSR/SSGI, which STATUS already
    listed, and decals, GPU particles and volumetric light, which it did not. They are
    `#[cfg(not(gizmo_forward_only))]`, with the reason, and STATUS says so. The missing three are
    ENGINE.md §3's sixth open item.

  Linting the path's test targets found test helpers only the desktop's tests use, dead there, and
  `test_gpu::headless_native_device` likewise. A new CI job, `forward-only`, lints the renderer and
  the facade with their test targets under `--cfg gizmo_forward_only` and runs their library tests.
- **Every shader's disk override is where hot reload looks.** Eight shaders looked for theirs at
  `crates/gizmo-renderer/src/shaders/<file>` instead of `demo/assets/shaders/<file>`: decal ×2,
  fluid ×2, particles, GPU physics ×2 and smoke.
  - Every demo started from the repository's root read those eight from the source tree at run
    time, not from its own build.
  - The studio never rebuilt them on an edit.

  `gizmo-renderer/tests/shader_overrides.rs` reads every loader's path and holds it to
  `demo/assets/shaders/` and to the file its `include_str!` compiles in.
- **The GPU bodies' collider overlay can no longer be turned on half-built, and costs nothing while
  it shows nothing.** `GpuPhysicsSystem` held an empty placeholder bind group until `enable_debug`
  built the real one. `toggle_debug` could turn the overlay on without it, and the next frame bound
  the placeholder to a pipeline reading five buffers: measured, wgpu's `IncompatibleBindGroup`. And
  `Renderer::enable_gpu_physics` turned the overlay on for every game, so each frame dispatched it
  to make no lines: they are made only for `set_debug_flags`' flags, and only the editor sets any.
  - The overlay is built whole with the system.
  - Its passes run while `set_debug_flags` asks for something.
  - `enable_debug` (whose device and flags arguments were unused), `toggle_debug` and the public
    `debug_*` fields are gone.
  - The shader reads the line buffer's capacity from the buffer (`arrayLength`) instead of a
    second copy of the number.

  `GpuPhysicsSystem::new` is 73 lines from 356: its buffers and its overlay are built by their own
  parts. `the_collider_overlay_runs_on_its_flags_alone`.
- **The GPU soft-body path (`gpu_physics`) is the CPU's step, with the element forces computed on
  the GPU.** Its shader had an integrator of its own, a copy of the CPU's that had drifted:
  - every body took the first body's `mu`, `lambda` and `damping`;
  - a floor was built in at y = 0.1 m;
  - an element stopped pushing at J < 0.05, where the CPU's limit is 10⁻⁴;
  - a massless node still fell, and a node that crept into a collider was never put back;
  - forces were summed in fixed point, which overflowed past about 2 × 10⁵ N;
  - each step started a thread to poll the device.

  The shader now computes only each element's four nodal forces, with the element's own body's
  material. They are read back, and the step ends in `SoftBodyMesh::advance_nodes`, the function
  the CPU step ends in. Two-way coupling comes with it: `GpuCompute::step_soft_bodies_coupled`.
  `GpuCompute::with_device` builds it on a device the caller has. Its fields are private, it
  waits on the calling thread, and a failed readback is `SoftBodyError::ReadbackFailed`. The CPU
  step is unchanged bit for bit; it was split around that function.

  `tests/gpu_step.rs` steps it beside the CPU on a real GPU. Measured, they are 0.7–5 µm apart in
  the air and millimetres apart after contact. On the old code the stiff block was 0.24 m off and
  the falling one stopped at 0.1 m. CI runs it under `gpu_physics`, where its GPU part skips.
- **A collider under a scaled parent takes the parent's scale, as its mesh does.** Behavioural.
  The physics read no scale at all; a child's offset followed its parents' scales but its shape did
  not, so a child collider written like its mesh came out the mesh's size divided by the scale
  above it. Now the ancestors' scales apply to the shape (`ColliderShape::scaled`, along the child's
  own axes with `scale_along`) for a body's children, the triggers it carries and parented static
  colliders; an entity's own scale is still its mesh's, as for every root body. A scene with a
  scaled parent over a child collider changes; one without does not (`headless_stress_test` is
  unchanged). `misket` writes its tray walls like their meshes now. `scaled_children.rs`, red
  without the scaling.
- **A scene's UI works in the editor's ▶ and in an exported game.** `gizmo_ui`'s systems (layout,
  clicks, sliders, toggles, drags, scrolling, tweens, text input, touch controls) come with
  `UiPlugin`, which a game adds to its own app; `PlayLoop` ran none of them. Measured: a 100 × 40 px
  button stayed at size zero and a click on it never set `Clicked`; a UI loaded from a file drew at
  the boxes the editor had last saved and answered nothing. The loop now runs them (`ui` feature),
  once the world has any UI, with the step's input as the world's `Input`. In the editor the game
  sees its Game panel: for its step its `WindowInfo` is the panel's render target, put back after,
  and its pointer is the one over the panel in that target's pixels
  (`EditorState::game_view_pointer`), or far off any UI when it is elsewhere — the game's UI was laid
  out to the window and hit in window pixels while drawn into a panel of another size and place.
  `a_scene_ui_is_laid_out_and_clicked_in_play`, and three studio/editor tests of the panel mapping.
- **A Lua call nothing answers is said, and can be answered.** `dialogue.show`, `cutscene.play`,
  `race.*`, `camera.follow` and (in the editor) `scene.load`/`scene.save` queued commands the play
  loop dropped in silence, and handed to no one, so not even a game with its own dialogue could
  answer them. `PlayLoop::take_unanswered()` gives them to the game before the next step; what is
  not taken is reported once per Lua call, `PlayReport::Unanswered { call }` (the editor's console,
  the runtime's stderr). `ScriptCommand::lua_call()` names the call. **Breaking** for an exhaustive
  `match` on `PlayReport`.
- **In the editor's ▶ and every exported game, nothing broke.** `PlayLoop` ran the bare rigid step;
  fracture, the break's pieces and sound, and soft bodies were in the facade's
  `cpu_physics_step_system`, which it now runs. That step also runs explosions now: nothing in the
  engine ran `physics_explosion_system`, so an `Explosion` did nothing. Covered by
  `play_breaks_explodes_and_swings_ropes` — before it, a pane hit by a ball stood whole, a crate in a
  blast stood whole and a rope's end hung where it started.
- **A `Breakable` without a body breaks.** The fracture pass asked for a `Velocity`, so a pane or a wall
  standing as bare collider was immune to every hit.
- **A broken body's pieces are hulls of their cells**, the shape the facade draws them with. They were
  spheres of 42 % of the cell's volume, which the drawn cells sank into and which rolled on forever:
  a crate's pieces were still rolling at 1.7 m/s after eight seconds, 14 m away. Now they rest within
  four seconds. `debris_comes_to_rest_on_its_own_shape`.
- **`Explosion::damage_radius` is the damage's reach**; it was read by nothing.
- **`Breakable::break_sound` plays**, at the body, from the facade's physics step (with `audio` and
  `render`); nothing read it.
- **A one-shot 3D sound starts on the engine's distance curve.** `AudioManager::play_3d` left the sink
  at rodio's own `1/d²`, and nothing updated it after: a script's `audio.play_3d` ten metres away
  played at 1 %.
- **A flock can come to rest.** `alignment` asked for full `max_speed` along the flock's heading
  however slowly it moved — six sheep split from `coban`'s flock walked on at 0.47 m/s for a minute —
  and now matches the neighbours' velocity. `separate` and `avoid_obstacles` pushed with
  `max_speed / distance`, jumping to nothing at the radius and saturating at a hard-coded 1 m; the
  penned flock chattered at 0.04 m/s. The push now falls from full speed at half the radius to
  nothing at it, at any scale.
- **A script sees each physics event once, at any frame rate** (`PhysicsEventLog`). It saw the last
  step's: a ball entering a zone once was counted 0 times at 30 fps and 4 times at 240.
- **An entity's `on_init(id, props)` runs**, once, before its first update. `Script::initialized`
  documented it and nothing called it.

- **The editor's Game panel is the game's own picture.**
  - It was the studio's forward path drawn from the game camera, with its own cascades and its own
    shadow and main passes, and in play mode a copy of the Scene panel. Neither was what the game
    draws: no deferred lighting, no SSAO, SSR or TAA, no HUD.
  - It is drawn through the game path now, by `gizmo::systems::render::draw_camera_into`. This is
    the body of the frame's own texture-camera loop, made public: one camera's whole picture, at
    the texture's size, with its own temporal history, submitted at once.
  - Covered by `the_game_view_draws_what_the_game_draws_hud_included`. Against the old path, 0 of a
    HUD box's 4096 pixels were in the panel.
  - Gone with it: the studio's `record_game_view`, `viewpoint::camera_frame`, and the `EditorOnly`
    flag its batches were keyed on so the old game view could leave the furniture out.
  - The Game panel draws one camera, as before: a split-screen game shows its primary camera there.

- **A headless app rolls back.** A `RollbackManager` was serviced by the windowed loop alone: it
  rewound and re-simulated a mispredicted tick there (`service_rollback`), and recorded every fixed
  step through a hook it handed `frame::run_fixed_and_update`. The headless runtime and
  `gizmo::simple::HeadlessFrames` (what every game's `--test` plays on) passed `|_| {}`, so a
  headless app with a `RollbackManager` (a dedicated host, a bot, a test harness) never rolled back
  and never recorded a tick, and `gizmo-app`'s `network` feature linked `gizmo-net` there for
  nothing, which the feature-powerset gate showed. Both are done by `run_fixed_and_update` now,
  which every runtime's frame goes through. **Breaking:** its `after_each_fixed_step` parameter is
  gone; nothing else used it. Covered by `a_misprediction_is_rolled_back_and_resimulated_by_the_frame`
  (removing the call leaves 0 ticks re-simulated where 5 are due) and
  `every_fixed_step_is_recorded_for_rollback_and_only_those`.

- **Particles far from the world's origin reach the frame.** The GPU simulations' level of detail measured a
  camera's distance from fixed points near the world's origin: the particles' from (0, 0, 0), the fluid's from
  (0, 5, 0). A camera 200 m from the origin drew no particle at all, wherever the particles were, so a city a few
  hundred metres off the origin, as `nfsu2-gizmo`'s is, had none in any street; a tank built elsewhere was likewise
  measured from the wrong place.
  - The particles are now measured from where they are: `GpuParticleSystem::region`, the box where the particles
    born since the set was last idle can be over their lives. It grows with a car's trail and starts again after
    the last one dies.
  - The fluid is measured from its own box (`FluidSettings::bounds_min`/`bounds_max`).

  `particles_far_from_the_worlds_origin_reach_the_frame`: particles 480 m out, seen from 10 m, are drawn. Measured
  from the origin, 0 of 16,384 pixels changed.

- **A lit particle is lit by the lights round it (`GpuParticleSystem::lit`).** A lit particle — smoke, dust, spray
  — took a fixed 0.4 of ambient and the sun, and no local light at all. So a night street's mist glowed grey
  everywhere, no brighter by its lamps or a car's headlights. Now it takes:
  - the sky's light (`scene_environment`), where the 0.4 was;
  - the frame's local lights, through their cones and cookies, on a rectangle's lit side, thrown forward by a
    Henyey–Greenstein phase (`GpuParticleSystem::scatter_anisotropy`, 0 — even — by default; about 0.5 for
    water's fine droplets);
  - the sun, through the puff's spherical normal as before, now over π like every matt surface.

  Local lights are taken once a particle, at its centre, in the vertex stage: a big soft puff drawn over itself
  many times would otherwise pay for every pixel. The particle's own group carries the view's clusters
  (`SceneState::view_cluster_buffers`) and the cookies, since group 0 gives them to the fragment stage alone.
  `a_lit_particle_is_lit_by_the_lights_round_it_and_dark_where_none_reaches`: on a dark night, particles beside a
  lamp add 84,803 to the frame and the same particles past its reach 956; with the old lighting, 20,332 and
  22,143.

- **Glass keeps the rain off what is under it.** The rain map (`gizmo_renderer::rain_map`) was drawn with the
  shadow casters, and glass casts no shadow: it lets the light through. So the rain fell through every window, bus
  shelter and glass roof, and a car's cabin took it under its windows — its parcel shelf soaked to a mirror and
  beaded behind the rear window (`nfsu2-gizmo`, a still from above its boot). A depth pass now says what it stands
  for (`Stops::Light`, `Stops::Rain` in `passes/shadow.rs`), and the rain map draws glass too. The rain's drops
  read the same map, so they no longer fall inside a glass roof either. `glass_keeps_the_rain_off_what_is_under_it`:
  1,000 texels dry under a pane and 6,912 wet in the open; all 1,000 wet with the glass left out.
- **A sealed surface's film no longer ripples.** The rain's rings (`rain_ripples`) rippled every soaked surface's
  film, a car's windows among them; on paint and glass the water stands in beads instead. Only a porous surface's
  film, and a puddle, ripple.

- **Two shadow-fade tests assumed the desktop's 100 m shadow range** and failed on the forward-only path, whose
  range has been 40 m since 2026-11-12 (`csm::SHADOW_DISTANCE`); nothing ran `gizmo-renderer`'s tests there. Their
  depths are fractions of the range now, and the largest step allowed per 5 cm is twice the fade band's average
  slope — 0.003 on the desktop, where 0.005 was written.

- **`Renderer::create_texture` built a material bind group with seven entries for an eight-entry layout** — the
  terrain's and the editor's stand-in white material. It goes through `assemble_single_texture_bind_group` like
  every other single-texture material, and returns an `Arc<wgpu::BindGroup>`.

- **The draw collection keeps what an object draws between frames, and works it out again only when the object
  changes.** `collect_draw_items` worked everything out about every object every collection — world matrix and box,
  instance data, batch key and the batch it names — reading each object's `Mesh`, `Material`, `GlobalTransform` and
  `MeshRenderer` to do it, a few hundred bytes each, apart from one another. In `nfsu2-gizmo`'s city (14 600 objects,
  11 495 drawn) those reads were most of the collection, and on the integrated GPU, whose CPU shares its memory with
  the frame being drawn, it took 11.4 ms against 3.5 ms beside a discrete one. What does not depend on the view is now
  kept per entity (`systems::render::kept`) with the batch each detail level went to, and dropped for an entity whose
  `Mesh`, `GlobalTransform`, `Material`, `MeshRenderer` or `PlanarReflection` was written since the last collection;
  culling, the detail level, `IsHidden` and the views that skip mirrors or the sky are still decided every collection.
  The walk's other lookups (`MeshRenderer`, skeleton, `LodGroup`, mirror, pool, editor-only, occluder) come from its
  query instead of a lookup each. Not kept: skinned objects, crossfading `LodGroup` levels, backdrops, and anything
  on a frame drawing wireframes. `LodGroup::pick_faded` no longer allocates a list of distances per object per
  collection. City, highway spot, 1080p, paired runs: collection 11.5 → 4.0 ms and frame ~26 → ~20 ms on the
  Radeon 780M; 3.5 → 2.4 ms on the RTX 3050. Test `kept_objects_draw_what_a_collection_from_nothing_draws`: after
  each of twenty-odd changes (moved, recoloured, shadows off, mirror given and taken, pooled, hidden, a `LodGroup`
  on and off, a batch let go while its object was hidden, an id despawned and spawned again, the camera across a
  detail level and turned away, wireframes, another shading mode) every record matches a collection from an empty
  cache, and at rest every record comes from a kept entry.

- **`GIZMO_MONITOR=<name>` and `GIZMO_VSYNC=0`, two switches for measuring a windowed run.** `GIZMO_MONITOR` opens
  the window borderless-fullscreen on the monitor whose name holds `<name>` (`DP-1`, `HDMI-A-1`): a measurement or a
  screenshot that must not cover the screen being worked on, and under Wayland, where a client cannot place its own
  window, fullscreen on an output is the only way to choose one. A name no monitor has opens no window and says
  which names there are. `GIZMO_VSYNC=0` presents without waiting for the display: on a 60 Hz screen every frame
  took 16.7 ms whatever it cost, and the frame times of an A/B were the screen's. The collection also sizes its
  draw list once and keeps the transparent sort's scratch across batches.

- **Meshes sharing buffers and a material are one batch, each instance with its own range.** A batch was keyed by
  its mesh — buffer and, since `MeshArena`, where in it the mesh starts — so a merged city was one batch per piece:
  14 620 batches for 68 materials, and every per-batch cost of the frame (idle bookkeeping, dealing cursors, a
  `DrawItem` with its handles, the draw-order sort) paid 14 620 times. The key is now the buffers, the material and
  the routing; where each instance's mesh lies in the buffers is the instance's own (`MeshRange`, dealt with the
  instances and reordered with them). `DrawItem::plan_draw` draws a run of instances sharing a range as one
  instanced draw and the rest a draw each, which the pass plan merges into one multi-draw; `record_draw` is gone
  (the veil depth pass plans too). Static city: 68 batches, collection 3.2 → 1.9 ms, recording 4.3 → 2.8 ms.
  Test `arena_meshes_of_one_material_are_one_batch` (six shapes of one material: one batch of six ranges; six copies
  of one mesh: one batch of one range); the frame tests over the arena still compare byte for byte.

- **A run of draws sharing what is bound is one indirect multi-draw.** Every pass that draws meshes — the z-prepass,
  the G-buffer, the forward pass, the forward surfaces' motion, the shadow maps — records through a `PassPlan`, which
  drops what is set again unchanged and replays each run of two or more draws with nothing set between them as one
  `multi_draw_indirect` / `multi_draw_indexed_indirect`, their arguments in a buffer made for the pass. It needs
  `INDIRECT_FIRST_INSTANCE`, now asked for where the adapter has it (`Renderer::multi_draw`); without it the plan
  draws one at a time, the same frame. With the opaque world ordered by pipeline, material and buffer, meshes in a
  `MeshArena` make a run per material. Static city measurement (11 685 draws, arena): forward recording 1.6 → 0.2 ms,
  `CommandEncoder::finish` 4.8 → 0.6 ms, the CPU side 12.9 → 6.3 ms. Tests: `a_plan_merges_runs_of_draws_with_nothing_set_between`
  (no GPU: deduplication, runs, argument packing) and `merged_draws_render_byte_identically` (thirty arena meshes,
  three materials, G-buffer, shadow, baked-lit and indexed: merged and single frames byte-equal; fails with a wrong
  first instance or base vertex in the arguments). The forward-only path's 160 GPU tests pass.

- **`MeshArena`: many meshes in a few shared vertex and index buffers** (`Renderer::mesh_arena`,
  `MeshArena::triangle_list` / `indexed`). A mesh made the ordinary way has a buffer of its own and every draw of it
  binds that buffer, which wgpu validates and tracks on the CPU when the frame is finished; a city merged into 14 600
  meshes is 14 600 buffers. Meshes placed in the arena share 52 MiB vertex slabs and 32 MiB index slabs (32-bit), each
  at its own range — new `Mesh::first_vertex`, `first_index`, `lod_first_vertices`, honoured by every draw in the game
  path and the studio's (an indexed one draws with `base_vertex`). A mesh's ranges are held by its clones and given back
  with the last; LODs go into the arena too. Batching keys tell meshes apart by their range, not only their buffer.
  Tests: slab bookkeeping (first-fit, merging, oversized meshes) and arena meshes sharing a buffer, on wgpu's noop
  backend; `a_mesh_in_a_shared_buffer_renders_byte_identically` (G-buffer, shadow, baked-lit and indexed meshes placed
  past a filler, frame byte-equal to their own-buffer twins; fails when a draw ignores the range).

- **GPU timing: `gizmo_renderer::gpu_timer`.** Where the device has timestamp queries (a desktop's and most phones'
  Vulkan), the draw writes a timestamp between each part of each view — `gpu.shadows`, `gpu.geometry`, `gpu.ssao`,
  `gpu.forward`, `gpu.ui`, `gpu.post` — and reads them back from a ring of three a few frames later, never waiting,
  into `Renderer::draw_laps` and from there the `FrameProfiler`. What a GPU-bound frame waits for, by pass.
- **Solid surfaces: `SurfaceMaterial::solid` / `Renderer::add_solid_surface_material`.** A game's surface that never
  cuts is drawn into the shadow maps and the depth prepass by the engine's depth-only pipelines, without running its
  function — which a surface that may cut runs for every pixel of every cascade. `dunya`'s textured terrain is
  registered so, and its shader reads only the layers a pixel shows: the frame's GPU time went from 24.2 ms to 18.6
  (Radeon 780M, 1280×800), the textured terrain costing what a flat one does.
- **`AeroPackage::default()` has no lift** (`lift_coefficient` −0.8 → 0.0). Every car whose game never set aero —
  all of them — carried a racing car's wing: grip rising with the square of speed, unasked. Set it for a car that
  has one (`pist`'s three laps went 121 → 97 s with the fixes below; their times are the test's own reference).
- **Vehicle: the wheel and the chassis take the same tyre force.** The chassis was pushed with the curve's force at
  the slip the wheel's implicit update left, the wheel balanced against the linearised one; at a crawl the two
  parted by enough to pump — a parked car fell into a slow spin on the spot (found by the lift change, which landed
  the test car a little differently). Rolling resistance is now a force at the contact (at most `Crr·Fz`, at most
  what stops it): as a wheel torque a light wheel crossed zero every other step and the car crept on. A spin the
  traction control or the brake lock sets after the update gives the curve's force at it (a locked wheel slides at
  full grip).
- **New: `RigidBody::contact_mass`** — a kinematic body that counts as that many kilograms in contacts (`nfsu2-gizmo`
  MOTOR-NOTLARI #20: a car running into a rail car at 15 m/s was thrown back at −90 m/s). Impulses are sized as
  between two bodies of those masses and the kinematic body's velocity takes its share for the rest of the step,
  without turning; what it took is `RigidBody::contact_response`, for a game to put into its path. Against a
  1 200 kg rail car a 1 200 kg car ends as against a dynamic car of that mass. The contact solvers ask
  `inv_contact_mass`/`responds_to_contacts` (bit-identical for every other body; the stress test's hash is unchanged).
- **Resting bodies cost half as much a step** (`nfsu2-gizmo` MOTOR-NOTLARI #26; measured by `many_sleeping_bodies`,
  513 boxes on 16 terrain cells of 2 048 triangles): at rest 1.03 → 0.5 ms a step, settling 3.9 → 3.1 ms, the
  terrain alone 0.10 → 0.015 ms. The step's per-body loops (both integrations) and the narrowphase and island solve
  ran through the thread pool whatever they held; handing a loop to the pool and waiting on it is tens of
  microseconds, several times a step. Each now runs on the calling thread under a threshold sized to its work
  (256 awake bodies, 64 pairs, 32 manifolds); results are bit-identical (the stress test's hash is unchanged).
- **A physics step marks changed only the bodies it moved.** Every body was written back to the ECS every step
  through `DerefMut`, a static or sleeping one included, so `Changed<Transform>`, `Changed<Velocity>` and
  `Changed<RigidBody>` matched every physics body every frame — and the render world's extractor, which copies a
  `Transform` when it is `Changed`, cloned all of them: 14 600 static bodies, 3.72 → 0.027 ms a frame. The values
  are still stored bit for bit (an equal `-0.0` is not left as `0.0`; the stress test's hash is unchanged); only the
  change tick is conditional. A body without children no longer goes through the compound-collider walk (a shape
  list, a boxed shape, a visited set and a stack per body per step, to arrive at its own collider): 513 sleeping
  boxes 0.32 → 0.27 ms a step. Regression: `a_step_marks_changed_only_the_bodies_it_moved`.
- **Later substeps leave static and sleeping bodies' broadphase bounds alone.** Every substep refreshed every body's
  bounds: a box, a hash lookup and a read of a tree node scattered in memory, to find a body that could not have
  moved still inside its fat box. The first substep of a `step` still refreshes all of them (so anything that moved a
  body between steps is caught, as before); a later one skips a body static or asleep at the pose it was refreshed
  at. 14 600 static bodies (`static_bodies_cost_a_step`, interleaved runs): 13.6 → 10.9 ms a step; 513 sleeping
  boxes 0.26 → 0.22 ms. Bit-identical (the stress test's hash is unchanged), and checked in every debug run: a
  skipped body's box must be one the tree already holds (`DynamicAabbTree::holds` / `SpatialHash::holds`, new).
- **The ECS bridge reads only the bodies that changed.** `physics_step_system` gathered every body every step — its
  collider cloned twice, its rows copied into the physics world, its broadphase box recomputed and looked up — and wrote
  every one back. Now a body is brought over when something may have moved it on the ECS side: a write to its
  `RigidBody`, `Transform`, `Velocity`, `Collider`, `PhysicsMaterial` or `Children` since the last step
  (`World::query_since`), a material or children taken off, its arrival in the body set — and always when it is awake,
  kinematic, has children or a force component. A static body, or a sleeping one nobody touched, is left as the physics
  world already holds it; written back are the bodies brought over, those a contact woke, and those the step moved
  while they stayed asleep (a sleeping member of a solved island takes its share of the position correction —
  `PhysicsWorld::moved_asleep`). Everything is read again when the record cannot vouch for the world: another ECS
  world, a tick that went back, or a body set changed outside the bridge (`add_body`, `remove_body_at`, `clear_bodies`,
  `sync_bodies`, `restore_snapshot`, a rewind). 14 600 static bodies 10.9 → 3.1 ms a step; 513 sleeping boxes
  0.22 → 0.11 ms. Bit-identical: an ECS-path scene with every kind of body and game-side write (compound, kinematic
  target and moved by hand, forces, a CCD bullet, teleports, velocity written to a sleeper, despawn/spawn, collider
  removed and put back, material and mass changes) gives the same ECS and physics hashes at every 100 frames as
  before, with and without frames advancing; so do the `chaos` storms. Debug builds check both premises on every
  step: a body left out holds in the physics world exactly what the sync would have written (rows, collider,
  generation, broadphase box), and a body not written back was not changed by the step.
- **Static bodies have a broadphase tree of their own, and a step's pairs come in id order.** The broadphase walked one
  tree against itself every substep, pairing static bodies with each other only for the narrowphase to skip them: with
  14 600 static bodies and nothing moving, a quarter of the step. `SpatialHash` now keeps the moving bodies and the
  static ones (new `insert_static`) in two trees and pairs the moving tree with itself and with the static one (new
  `DynamicAabbTree::query_pairs_with`); two static bodies are never a pair. 14 600 static bodies: 3.1 → 1.8 ms a step.
  The split changed the order the pairs came in, and that order was the collision events' order — `vinc`'s wrecking
  ball broke 25 blocks instead of 27, because the fracture system spawns debris in event order. The island solve never
  cared; the events did, and a rollback (which restores bodies, not a tree's history) could have replayed a step's
  events in another order. The narrowphase now takes its pairs in id order, so a step's outcome is a function of the
  bodies alone (`tests/broadphase_order.rs`: a pile whose broadphase is rebuilt backwards gives the same events every
  step and the same final state).
- **Terrain is solid below its surface: a heightfield pushes a body up out of it, never through it or off an
  edge.** Each terrain triangle was handed to GJK/EPA as the whole other body — a plate with no thickness and open
  edges — and two of its answers were wrong for ground: a body sunk past halfway was pushed out *below* the plate (a
  box tilted 20° and sunk 0.42 m got a normal pushing it down, and fell through to y = −30), and a body overlapping
  a triangle a little was pushed sideways over an edge the next triangle continues — the "ghost" collision. Where two
  fields of a tiled world meet it was a wall: a box sliding across stopped with its nose on the seam, and in `dunya`
  a parked car left across one took impulses of 8 000–21 000 N·s when its cell reloaded and, in half the runs, fell
  through the ground (CI's determinism job failed on it). Now a terrain contact (`NarrowPhase`, per triangle) pushes
  along the triangle's face normal, by how far the body's deepest point lies below its plane, where that point is
  over the triangle; EPA's answer stands where it is the face normal already, and over a **ridge** — an edge the
  field folds down from by more than 5° — where it points out of the surface. The speculative path (CCD bodies near
  the ground) follows the same rule, so a field no longer offers its border edge to a body over the next one: a CCD
  ball rolling across a seam was thrown 0.6 m up. `dunya` passes in every run (8 of 8), the parked car's largest
  vertical speed 29.7 → 4.1 m/s (the 1.4 m drop it is spawned with), and its runs are bit-identical again. Tests:
  `narrowphase::tests` (sunk tilted box, seam, ridge) and `tests/heightfield_collider.rs` (a box across a seam, a
  CCD ball across a seam, a tilted box sunk into the ground). Triangle meshes: see the next entry.
- **A triangle mesh is ground too.** The same per-triangle EPA gave the same two wrong answers on a mesh — a box sunk
  tilted into a flat mesh fell through to y = −10.5, a box sliding from one mesh onto the next stopped at the seam,
  and a CCD ball rolling across hopped 7 mm. A mesh says nothing about which side is solid (a road and a wall are both
  just triangles, and the winding is whatever the file had), so each triangle is taken from the side the body is on,
  and then the terrain rule applies. Telling a ridge from a seam needs to know what is across each edge: new
  `TriMeshShape::ridges` (`edge_kind`, `EDGE_FLAT` / `EDGE_RIDGE_FRONT` / `EDGE_RIDGE_BACK`), measured once when the
  collider is built — by position, so triangles that share a corner by value rather than index still meet — and
  rebuilt on load. The speculative path offers the nearest feature only from a triangle with a ridge on the body's
  side, never from a border edge. Tests: `narrowphase::tests` (a sunk box is pushed up whichever way the mesh is
  wound; a ball rests on a mesh ridge) and `tests/mesh_ground.rs` (sunk box, a box and a CCD ball across a seam), each
  failing against the rule it covers.
- **A body with CCD rests on the ground as any body does: touching it, with friction and rolling resistance.** A
  0.2 m ball rolled at 1 m/s with rolling friction 0.08 stops in a quarter of a second; with CCD it rolled on for eight,
  three to four metres, until damping stopped it — on a box floor, on terrain and on a mesh alike. Two causes:
  - **It never touched.** A speculative contact halts a body a skin (1 cm) short of the surface, and it did so every
    step, so a CCD body at rest hovered; on terrain it had no real contact at all, and a speculative contact carries no
    friction. A body already within the skin now closes the rest and touches (`Gjk::speculative_contact`); one
    arriving from farther is still halted the skin short, as the tunnelling guarantees need.
  - **The solver it went to had no rolling row.** An island with a CCD body is solved by the split-impulse path, and
    rolling resistance existed only in the TGS path. Both now run one `rolling_row` (the TGS path bit for bit as
    before). `golf`'s ball, which carries rolling friction 0.08 that never acted, now stops where its course puts it;
    `pinbol` and `lobut` pass unchanged. Test: `tests/ccd_resting.rs`, each cause caught alone.
- **`chrono` is gone; a log record's time comes from `jiff` (native) and the browser's `Date` (web).** RUSTSEC-2026-0543
  declared `chrono` unmaintained with no safe upgrade, and `cargo deny` — a CI gate — failed on every push since. It
  was used once, for the `HH:MM:SS` a `gizmo_log!` record carries: `jiff::ZonedDateTime::now()` gives the same local
  time with the system's zone. The web build printed the UTC time of day there, labelled as the time; it now asks
  `js_sys::Date`, which knows the visitor's offset (`js-sys` was already in the wasm graph through `web-time`).
- **A big static scene's frame costs half the CPU** (`nfsu2-gizmo` MOTOR-NOTLARI #29; measured by
  `a_static_city_frame_cpu_cost`, 14 620 static entities of 68 textures each with its own mesh, median of a release
  run): collecting draw items 11.7 → 2.8 ms, material sync 1.7 → 0.03 ms.
  - The batcher writes each object to one flat list in walk order and deals it into per-batch runs of flat arrays
    afterwards; a batch is found through the slot the entity used last time, checked against its key. Each object
    used to be pushed into its batch's own six vectors — a handful of scattered heap buffers per object when every
    object is its own batch (6.4 → 2.8 ms).
  - The draw list is handed over instead of cloned (every item's `Arc`s and shadow chunks were copied a second time
    each frame, and the previous copy dropped); a batch's spatial reorder is skipped when it is the identity (six new
    vectors a batch a frame, for one-object batches); `MeshRenderer` is read once per object; `InstanceRaw`'s
    builders are `#[inline]` (each was a 144-byte copy across the crate boundary).
  - The ECS's archetype column map is FxHash: every `Query::get` hashed its `ComponentKey` with SipHash.
  - `sync_material_descriptions` reads only materials and descriptions written since it last ran: new
    `World::query_since` (a read-only query whose `Changed`/`Added` mean "since this tick", for a pass outside any
    schedule) and `World::id` (a world's identity, so a tick moved into another world — the editor's ▶ moves
    resources — is not taken as a reference there).
- **Vehicle powertrain knobs**, each off by default (`nfsu2-gizmo` MOTOR-NOTLARI #21, #23, #24): `VehicleTuning::
  {shift_time, shift_torque_share, fuel_cut_rpm, engine_brake_curve}`, `AeroPackage::drag_coefficient_off_throttle`,
  `VehicleController::{extra_crank_torque, shift_remaining, shift_to, engine_brake_torque}` (engine braking reaches the
  driven wheels as brake torque, so it never drives a stopped car backwards), and `Wheel::traction_circle_weight`
  with `pacejka_combined_weighted` (traction counted `w` times into the friction circle: power oversteer without
  touching the tyre's stiffness).
- **`RigidBody::contact_spin_share`** (default 1.0, bit-identical): the share of a contact impulse's turning effect a
  body takes, used both to size and to apply the impulse — PhysX's contact inverse-inertia scale (#22b).
- **Fixed: the default material imposed its bounce.** `PhysicsMaterial::default()` asked `restitution_combine: Max`,
  which outranks everything: a body with no material bounced at 0.3 off a surface that asked `Min` and 0.05. The
  default is `Average` now, the lowest priority; `bouncy(e)` asks `Max` itself. Default against default is unchanged
  (the stress test's hash is the same) (#22a).
- **Vehicle: a crawling car behaves.** Three causes, one symptom family (`nfsu2-gizmo` MOTOR-NOTLARI #17, #19):
  - The wheel forces of a step are summed and applied once (Jacobi). They went into the body's velocity wheel after
    wheel, each reading what the one before had changed, so left and right turns of a symmetric car were not mirror
    images (`left_and_right_turns_are_mirror_images`).
  - A tyre's lateral force never pushes the contact past standing still in one step. At a crawl (`ref_vel` held at
    0.5 m/s) the linear tyre was a damper stiff enough for explicit Euler to overshoot: a parked car rocked in yaw at
    ±0.2 rad/s and rounding noise grew into a left/right asymmetry within ten steps of landing.
  - **New: `Wheel::rolling_resistance`** (`Crr`, default `DEFAULT_ROLLING_RESISTANCE` = 0.012). There was none; a
    step-end rule that zeroed every slow unpowered wheel stood in for it, and also locked crawling undriven wheels on
    the ground, so a heavy car driven by one axle could not pull away gently. That rule now applies in the air only
    (`a_heavy_car_driven_by_one_axle_pulls_away`, `a_parked_car_comes_to_rest_and_stays`).
  **Behaviour change:** vehicle trajectories differ at the bit level; a car coasting slows by rolling resistance.
- **Fixed: events are rotated on every runtime, once.** Rotating event queues was the windowed `App`'s alone, for
  the types its own `add_event` named: under `HeadlessFrames` and the headless `App` no `EventReader` saw anything, a
  plugin's event type was never rotated, and `PlayLoop` rotated `CollisionEvent`/`TriggerEvent`/`HitEvent` itself —
  twice a frame for a game that had also `add_event`ed one. The world now rotates every queue registered with
  `init_events` (`World::update_events`, new), and the frame (`run_fixed_and_update`) calls it once, first thing.
  **Behaviour change:** `PlayLoop::step` no longer rotates; code that drives it on a bare world calls
  `world.update_events()` once a frame, and `HitEvent`s are readable the frame after they happen, as every event is.
- **Nested system groups.** A chain's element, or `add_systems`'s, can be a chain or a tuple:
  `(a, (b, c), d).chain()` runs `b` and `c` (unordered) between `a` and `d`. A tuple or a chain takes `run_if`, asked
  once per schedule run for the whole group (`SystemGroup`, new).
- **Plugins:** `add_event`, `add_state`, `on_enter`, `on_exit` on `AppLike`; `add_event` on the headless `App`;
  `Local` in the prelude. Found by `kurye`, the forty-third game (states and events in one plugin).
- **Fixed: `with_simple_scene` and `PhysicsPlugin` together stepped physics twice a frame.** The simple scene's hook
  stepped physics by the frame's time and the plugin on the fixed schedule: a ball fell 19.5 m in a second instead of
  4.9, in the window only (a `--test` runs the plugin, not the hook). `air_drag` and `bounce` ran like this.
  `PhysicsPlugin` leaves `PhysicsSteppedBySchedule` (new) in the world; the hook leaves physics to the schedule when
  it is there, and `FixedPhysics::advance` warns once.
- **A plugin writes what an app writes.** `app.add_systems(Update, (a, b).chain())` and `app.insert_resource(..)` on
  the `&mut dyn AppLike` a `Plugin::build` gets, as on `App`; `AppLike` is in the prelude beside `Plugin`. Found by
  `sapan`, the forty-second game and the first written as a plugin: a `Startup` system, `Update` systems with
  `run_if`, an exclusive system in the chain, `LifetimePlugin` and `PhysicsPlugin` — the same plugins in the window
  and in its `--test`.
- **A kinematic body moved by its `Transform` carries what stands on it.** An animation, a script or the game writing a
  kinematic body's `Transform` left it with no velocity, so `platform_carry` had nothing to give a character on it: a
  platform keyed in the animation timeline slid out from under the player. The physics step now carries such a body
  from where it left it to the new pose, as if to a `KinematicTarget`, and stops it once it arrives
  (`RigidBody::pose_driven`, new); `FixedPhysics` cuts the move across a frame's steps. `PhysicsWorld::last_pose`
  says where the last step left a body. A body driven by its `Velocity` is unaffected. Found by `tirman`, the
  forty-first game and the first to use keyed animation: its ferry carried the player 0.06 m before, 3.80 m now.
- **Two texture slots freed on the desktop's forward and G-buffer passes.** WebGPU allows 16 sampled textures a stage
  and a pipeline layout counts all its groups offer. Group 0 carried the reflection-probe array and the sun's cascades
  for the forward-only path's lit shaders, which have no group of their own for them; the desktop, which reads both
  from its own groups, bound placeholders and the same cascades there anyway. Those bindings are the forward-only
  path's only now: the desktop's forward lit layout holds 13 sampled textures instead of 15, its deferred lighting
  layout 14 instead of 16. A test asks wgpu how much room the forward lit layout has (3; it was 1, which is why a
  clear-coat map failed validation).
- **glTF clear coat and anisotropy are imported.** `KHR_materials_clearcoat` (`clearcoatFactor`,
  `clearcoatRoughnessFactor`) and `KHR_materials_anisotropy` (`anisotropyStrength`) were not read at all, so a model's
  car paint or brushed metal loaded bare although the engine draws both. Their factors are read now; their textures
  and the anisotropy's rotation are not (the engine has the factors, and runs anisotropy along the mesh's tangent). The
  inspector's anisotropy slider is 0–1, the range `Material::with_anisotropy` keeps (it offered −1).
- **SSAO without halos.** Three faults, each measured: the 5×5 blur and the half-resolution upsample averaged
  whatever was next to a pixel on screen, so a near object's edge took the darkness of a corner behind it (a pole 3 m
  in front of a room corner: 78 of its 256 pixels darkened; now 0) — they now keep to one surface, by the G-buffer's
  position and normal; the range falloff `smoothstep(0, 1, radius / distance)` never ended, so every near object laid a
  faint shadow on what stood a metre or two behind it (492 wall pixels darkened; now 0) — it now counts an occluder
  whole within the radius and not at all past twice it; and the sample kernel was random per quality level, so 32
  samples were not a better estimate than 16 — it is stratified now, and the error against 64 samples falls with
  every level (8: 2418, 16: 2169, 32: 2024). AO looks a little different everywhere: what was halo is gone.
- **Exclusive systems: `fn(world: &mut World)` in a schedule.** No scheduled system could hold `&mut World` —
  `.exclusive()` only isolated a `&World` system — so despawning what a query found or reorganising the world had to
  live in the app's `set_update` hook. A function of `&mut World` (optionally `, dt: f32`) is now a system that runs
  alone in its batch with the whole world, after every earlier batch's commands were applied; run conditions, `then`
  and `World::run_system` carry it, and a `Result` it returns goes to the error handler. `System` gains the provided
  `takes_world_mut` / `run_mut`. `LifetimeSystem` is one: its two `unsafe` views and its command queue are gone, and it
  despawns in a world without a `CommandQueue` (it did nothing there). **Breaking:** `LifetimeSystem::run(&World)`
  panics — call `run_mut`, or schedule it.
- **Sprites and texts in the studio's inspector and ➕ menu.** Both were loaded from a scene and drawn, and neither
  could be added or changed in the editor. Their sections (`gizmo_editor::inspector::two_d`) edit every field — a
  sprite's image and normal map dropped from the asset browser, its filter, size, colour, anchor, UV rect, flips,
  layer, lighting and space; a text's content, face (a `.ttf`/`.otf` dropped), size, colour, anchor, alignment, wrap
  width, vertical layout and space — with a ◆ on each animatable one. A new sprite is a square of the engine's own white
  (`AssetManager::WHITE_TEXTURE`, now a sprite image name `Renderer::sprite_image_by_name` makes, as a material's white
  is made), a new text is in the default face: names a scene keeps. A rich text is edited as its parts (words, colour,
  size, face; added, removed, or the text turned plain), its spans' byte offsets made again from the parts on every
  edit so a look stays on its words. `TextSpan::new` makes a part in the text's own look.
- **Fixed: a mesh spawned with `MeshBundle` was invisible in the studio.** `MeshBundle` puts `Handle<Mesh>` and
  `Handle<Material>` on the entity; the game's draw looked them up in `Assets`, the studio's viewport asked for `Mesh`
  and `Material` components only — so the mesh was in the game and not in the editor (a whole cube missing,
  `an_entity_made_from_asset_handles_is_drawn_in_the_editor_viewport`), a click went through it and its selection
  box was missing. The viewport walks both now; picking and the selection box go through
  `gizmo_studio::drawn_mesh::DrawnMeshes`, which answers from either.
- **The inspector keys a field where it shows it: a ◆ beside every animatable field.** On an entity with a
  `KeyedAnimationPlayer`, a click keys the field at its value now at the playhead — its track made by the first click —
  as Godot's property key icon does; one undo entry per key. The engine's rows and a game component's registered
  field (`"Health.hp"`) alike. A test now fails for an animatable field with no ◆, and found thirteen material fields
  with no inspector row at all — emission, ambient, anisotropy, clear coat and its roughness, subsurface, alpha
  cutoff, reflectance, transmission, thickness, absorption tint and distance, specular tint — plus the UV transform,
  the camera's exposure and the lens's sensor height: all have rows now. Sliders in these sections size to the row
  they are in (`inspector::key::fit_slider`), so the sections fit a 260 px inspector, which they did not.
- **Material maps' strengths and UV transform are animatable: a scrolling surface is a keyed `Material.maps.uv_offset.x`.**
  `normal_scale`, `emissive_factor`, `occlusion_strength`, `lightmap_intensity`, `uv_scale`, `uv_rotation` and
  `uv_offset` (the vectors lane by lane) join the engine's animatable fields. They were left out because the material
  bind-group cache (`AssetManager::load_material`, keyed by the maps' values) never evicted, so each value an animation
  took kept a uniform buffer and a bind group for the renderer's lifetime. **Fixed:** an entry nothing outside the
  cache holds is dropped when the next one is made — 600 frames of a scrolled offset leave 5 entries, not 602. This
  holds for any material whose maps change, keyed or not.
- **A headless build plays tweens and keyed clips.** `gizmo_app`'s headless loop — a server, a build without
  `render` — now advances the animation clock after each frame's commands: `Tween`s and `KeyedAnimationPlayer`s move,
  on the simulated delta. Until now only the draw path ran them, so on a server a tween never moved and a keyed door
  never opened. Both drivers call one function, `gizmo_animation::system::advance_animation` (tweens, then keyed
  players), so they cannot drift; `gizmo-app` depends on `gizmo-animation`, the facade's `headless` feature turns on
  `animation`, and `full_scene_registry` saves `Tween` and `KeyedAnimationPlayer` without `render`.
- **Keyed property tracks: a clip animates component fields by name.** `Track::property("lamp",
  "PointLight.intensity", …)` keys one field of an entity's component — or one lane of a vector,
  `"Sprite.color.w"` — with new value channels (`Keyframes::Scalar` / `Vector2` / `Vector3` / `Vector4`, linear,
  step or cubic). The names are the world's `PropertyRegistry` (`gizmo_animation::property`): typed getter/setter
  pairs, written through `Mut` only when the value moves, so `Changed<T>` and the render world's copy see the change
  on its frame. The engine's fields (`gizmo_renderer::property_animation::engine_properties`) are what both draw paths
  re-read every frame — material per-instance factors, lights, the camera's projection and exposure, sprite and text
  colour and size, post-processing — and a game adds its own (`gizmo::animatable_properties(world).register(…)`). The
  driver runs after the colour tweens, so a keyed field wins over a `ColorTween`; an unknown name or wrong kind warns
  once and is skipped. A clip saved before this loads unchanged (`property` is omitted for a transform track). The
  ANIMATION tab gains **+ Property** (the entity's animatable fields, grouped by component), a ◆ per property row, and
  ◆ Key now keys the entity's property tracks too; a row that cannot play is drawn in the warning colour with the
  reason. `animated_transform` pulses a lamp and fades its satellite, and has a `--test`. `TrackError` gains
  `ChannelMismatch` and `InvalidPropertyName`; `Track` gains `property`. The player it plays on is renamed for what it
  now does: `KeyedAnimationPlayer` in `gizmo_renderer::keyed_animation`, driven by `keyed_animation_system`, saved in a
  scene as `KeyedAnimationPlayer` (it was `TransformAnimationPlayer` / `transform_animation` /
  `transform_animation_system`, never released and in no saved scene, so there is no alias).
- **Keyed transform animation, driven by the engine and keyed in the editor: `KeyedAnimationPlayer`.** A door, a
  platform, a camera move: a clip of position/rotation/scale tracks on an entity (an empty target name) or on named
  entities below it. The engine's frame now drives it (`keyed_animation_system`, in `advance_frame_clocks` beside
  the tweens — windowed and headless alike), and a paused player follows its playhead; until now nothing drove it
  unless a game scheduled `animation_system` by hand (removed, with `player::Animated`; `gizmo_animation::register`
  only registers types). Saved with a scene (`serde` on the clip types). The ANIMATION tab keys it as Godot does:
  ＋ Dönüşüm animasyonu adds the player, ◆ Key records the selected entity's transform at the playhead, keys drag and
  delete, ▶ plays, one undo entry per edit (`EditorAction::TransformClipChanged`). `Track::set_key` / `remove_key` /
  `retime_key` keep the keys sorted. Reached as `gizmo_renderer::keyed_animation`.
- **Reciprocal collision avoidance for navigation agents: `gizmo_ai::avoidance` (ORCA).** A `NavAgent` now picks,
  after following its route, the velocity nearest the one it wants that runs into none of its ten nearest neighbours
  over the next `time_horizon` seconds, each pair sharing the change — RVO2's algorithm, as Godot's and Unity's agent
  avoidance are. Two agents meeting head-on step aside and pass where they used to walk into each other; a crossing
  crowd does not touch. `NavAgent::avoidance` (on by default), `radius` (0.4 m), `time_horizon` (1.5 s),
  `with_avoidance` / `without_avoidance`; an agent with it off, or idle, is avoided without being expected to step
  aside. Deterministic: two agents in a perfect mirror both keep to the right rather than stop face to face. The
  neighbour search starts at a few body widths and widens only when it has not found ten (`karinca`, 600 ants: the
  worst AI frame 12 ms → 4.6). `karinca`'s ants avoid at their own scale (0.15 m).
- **Normal-mapped sprites: `Renderer::set_sprite_normal_map`.** A sprite image can carry a tangent-space normal map
  (linear, red right, green up, blue out of the picture) that its lit sprites are shaded with, so bricks catch a torch
  on their edges; the map's frame follows `flip_x`/`flip_y`. The map's path rides in `ImageName::normal_map`, so a
  scene saves it and a reopen loads it — as a copy of its own, so sprites drawing the image without the map stay flat.
  `set_sprite_normal_map_rgba` for a map made at runtime.
- **2D shadows: `LightOccluder2D`.** A polygon or a line in an entity's plane (`polygon`, `line`, `rectangle`) stops
  point and spot lights from reaching the lit sprites behind it, in the world's XY plane — Godot's
  `LightOccluder2D`. A pixel inside a closed occluder is not in that occluder's own shadow, so a wall's sprite stays
  lit on the side facing the light. Up to 256 edges and 32 occluders a frame; saved with a scene.
- **Lit sprites: `Sprite::lit()`, `Tilemap::lit()`, `SpriteAmbient`.** A lit world sprite is lit by the scene's own
  point, spot and directional lights and its sun — read from the view's scene uniforms, the same ranked array and the
  same falloff and cone (`gizmo::common`) as a 3D surface's, Lambert over the sprite's plane facing the camera — over
  an ambient that is white unless a `SpriteAmbient` resource darkens it (Godot's `CanvasModulate`): a 2D night scene
  with torches. Unlit, the default, draws as before; screen sprites are never lit. Rectangle lights light 3D surfaces
  only.
- **Gizmo Studio on a game, and ▶ in a world of its own.** `gizmo_studio::run(Some(StudioGame::new(name, setup,
  update)))` opens the studio on a game written in Rust (`with_components`, `with_render_settings`, `with_app` for its
  plugins and embedded files); `demo/src/bin/dunya_studio.rs` opens it on `dunya`. ▶ builds a fresh world from the
  edited scene, moves the editor's resources there (`World::move_resources_to`), starts the physics and Lua afresh,
  sets the editor's selection and undo history aside (`EditorState::enter_play`), runs the game's setup in the render
  hook and its frame every frame — the frame its own binary runs — instead of `PlayLoop`'s; ⏹ moves the resources back
  and drops that world (`gizmo_studio::pie`). This replaces the lossy snapshot restore: an entity deleted under ▶ came
  back without its mesh or parent and often with another id, the physics world was not restored, and a game's state
  pointed at moved ids. The studio binary is `gizmo_studio::run(None)`.
- **Animation layers: `AnimationLayers`.** Clips laid over the pose an entity's player or state machine makes, on the
  joints a `BoneMask` names and everything below them, each with its own playhead and a weight that fades
  (`play(layer, clip, fade, looped)` / `stop(layer, fade)`): `LayerBlend::Override` replaces the masked joints' pose
  by the weight, `LayerBlend::Additive` adds the clip's motion from its own first frame. Saved with a scene. `dunya`'s
  people do a job while walking on an upper-body layer (`spine` up), their legs still walking.
- **Root motion: `RootMotion`.** One joint's travel across the ground (named, or the skeleton's root) is taken out of
  the pose each frame — the joint drawn over its bind position, its height kept — into `RootMotion::delta`, running on
  through a loop's wrap; `RootMotion::applied()` has the engine add it to the entity's `Transform`
  (`apply_root_motion`), `read()` leaves it for a character controller. Such an entity is posed every frame.

- **Blend spaces: `BlendSpace` in an `AnimationState`.** A state of `AnimationStateMachine` blends several clips by a
  parameter (`set_parameter` / `set_parameter_2d`) — a walk and a run by speed, the directions of a strafe — with
  gradient-band weights (no triangulation; 1D and 2D alike). The clips keep step: a blended state's playhead is a phase
  and each clip is sampled at that phase of its own length, the phase going round at the weighted cycle length. Fades
  run between any two states, blended or not (`ActiveBlend::from_state` replaces `from_clip`/`to_clip`).
  `AnimationState::clip` / `blended` / `once` / `at_speed` build states. `dunya`'s people and animals walk and run
  through one: no more snap between walk and run at a threshold.
- **Skeletons are posed as often as they are drawn big: `gizmo_renderer::animation_lod`.** The draw records how
  tall each skeleton was drawn (camera or shadow map, the largest of the frame's views); the animation systems pose
  it every frame from 120 px, every 2nd/4th/8th as it shrinks (staggered by entity), and not while nothing draws it —
  its playhead and fades still advance. Only frames where the driver's own clock is all that moved are thinned: a
  skeleton never posed, a clip or state switched, a playhead set by hand (the editor scrubbing a paused game, a
  reopened scene), a clip table edited — each is posed that frame, whatever its size. `AnimationPlayer::update` /
  `AnimationStateMachine::update` (`AnimationUpdate::Always`) opts out for a pose read off screen. Where nothing records
  (headless steps) every skeleton is posed every frame, as before; the studio's own view records what it draws at
  full rate. `dunya`'s 127 characters: 3.7 ms of preparation → 0.6.
- **A view is drawn at its own size: `Renderer::with_view_targets`.** A camera with a viewport (a minimap, a player of a
  split screen) or a texture of its own was drawn at the window's size and its picture squeezed into its rectangle,
  paying for every pixel of the window. Now its screen targets — depth, G-buffer, HDR, SSAO/SSR/volumetric, the edge
  filters, the fluid's — are its own, made once per size (1 ms) by the same code as a window resize and swapped in for
  its draw; the renderer's states, settings and pipelines stay shared (`gizmo_renderer::view_targets`). A view of a
  size of its own keeps its own temporal history, the first split-screen view included. `dunya`'s map on a Radeon
  780M: the frame's GPU time 16.8 ms → 11.6. FXAA reads its texel size from its input rather than a uniform.
- **`ShadowSettings::resolution`, and integrated GPUs start at 2048.** The sun's cascades' size is a setting, made
  again the next frame it changes (`ShadowSettings::for_device` is what `Renderer` starts with): an integrated GPU's
  four cascades are 2048² rather than 3072², which took `dunya`'s shadow pass on a Radeon 780M from 5.1 ms to 2.8.
- **`Camera::detail`: `CameraDetail::Simple` for secondary views.** A minimap, a rear-view mirror or a monitor drawn
  without the sun's and the lights' shadow passes, ambient occlusion, volumetric light, bloom or mirrors. `dunya`'s
  minimap drawn in full cost about 7 ms of GPU and 7 of CPU a frame on its laptop's integrated GPU; simple, about 3 of
  GPU.
- **The engine's frame times its parts.** With a `FrameProfiler` in the world, `prepare_frame` records `render.sync`,
  `render.models`, `render.animation`, `render.effects`, the draw `render.viewports` / `render.ahead` /
  `render.mirrors` / `render.camera`, and each view `view.setup`, `view.batch`, `view.shadows`, `view.geometry`,
  `view.forward`, `view.ui`, `view.post`.
- **`dunya --bench [frames]`**: the game played by its autopilot and drawn off-screen on the GPU, with the frame
  split into game, loading, preparation and encoding, and GPU time, the engine's parts and the draw counts — where a
  frame goes, without a window. `DUNYA_BENCH_NOMAP=1` and `DUNYA_BENCH_OFF=ssao,taa,…` measure what a part costs.
- **`FixedPhysics` times its parts.** With a `FrameProfiler` in the world, each step records `physics.vehicles`,
  `physics.characters`, `physics.step` and `physics.history` — what a game needs to see which part of its physics a
  frame went to.
- **`Raycast::ray_shape_within`** (and `ray_heightfield_within`): a ray no further than a reach, the heightfield's cell
  walk stopping there instead of at the field's far side.
- **`dunya`: an FPS meter.** F3 shows FPS, the mean and worst frame, the loop's update/render/draw, the game's costliest
  steps, the physics parts and the frame's draw counts; `GIZMO_PROFILE=1` prints the same every five seconds. The
  headless self-test prints it too.
- **A surface over a volume: `Surface::absorption` and `SurfaceInput::behind_distance`.** The frame behind glass
  now keeps its depth too (`BehindSurface` copies the depth buffer with the colour; group 0 binding 14), and a game's
  surface drawn through it is told how far behind it the opaque world is — the depth of water under a lake. A surface
  that sets `absorption` (per metre, a channel at a time) becomes the top of a volume reaching that world: what shows
  through is dimmed by `exp(-absorption · depth)`, and its `albedo` is the colour the volume scatters where it is too
  deep to see through, lit like any surface. Zero absorption is the thin pane glass always was.
- **`dunya`: real water.** The lakes are a transmissive surface over that volume: the bottom shows through near the
  shore, refracted by the ripples, and the water turns teal and then dark green as it deepens; a band of foam breaks
  along the shore where the bottom is within 30 cm of the surface; the sky and the sun reflect by Fresnel.
- **`WheelVisual`: a drawn wheel that follows a `VehicleController`'s wheel.** On a wheel's entity it names which of its
  vehicle's wheels it is (the vehicle being its nearest ancestor with a controller — nothing names an entity, so a
  saved scene reopens whole), and `wheel_visual_system` puts it at the end of its strut, steered, and rolling the way
  the car goes. The entity can be deep inside a loaded model: the pose is worked out through every ancestor down from
  the chassis, and the wheel keeps the axis and size its model gave it. Runs after the vehicle controller in the
  gameplay schedule and in `FixedPhysics`; registered for scenes. Every car demo did this by hand.
- **`dunya`: real cars and a boat.** The cars are KayKit's sedan, hatchback and taxi (CC0), their physics set to the
  models' wheels (track 1.62 m, wheelbase 2.3 m, radius 0.33 m) so the wheels turn in their arches, drop with the
  suspension and steer — through `WheelVisual`. The boat is Kenney's speedboat (CC0), its hull sized to the model.
- **A glTF model placed by name: a `GltfModel` alone is built from its file.** A root carrying only a `Transform` and
  `GltfModel::new(path)` gets the file's nodes, meshes and materials as its descendants on the next frame, exactly as
  `Commands::spawn_gltf` makes them (its `Transform` kept), then its skeletons and clips from `resolve_gltf_models` — to
  an `AnimationPlayer` already on the root if there is one, so a clip chosen before the model existed is the one it
  starts in. Code that holds only the `World` (a game's update, a chunk being loaded) can now place a model; the file
  is imported once per path and every later instance, each with its own skeleton, comes from the cache. Until now a
  bare `GltfModel` was given skeletons and clips for meshes it did not have and drew nothing.
- **`dunya`: real characters, trees and houses.** The player is a skinned, animated KayKit knight and the villagers are
  its rogue, mage and barbarian (CC0, Kay Lousberg), embedded in the binary: the clip follows the body's speed (idle,
  walk, run, in the air) at a rate matched to it, and gathering, talking and building play their own. Trees, rocks,
  village houses and a well are KayKit's *Medieval Hexagon Pack* models. Trimmed and packed copies (3.6 MB in all) are
  in `games/assets/`, each folder with its licence and what was done to the files.
- **`dunya`: lakes that ripple.** The water is the game's own transparent `SurfaceMaterial` (`su.wgsl`): flat in its
  geometry, so boats and swimmers float where they always did, with ripples in its normal — four drifting waves, faded
  with distance — and the engine's lighting giving the sky's and the sun's reflection, dark at night rather than the
  fixed blue a sky colour baked into a shader would give. Opaque where the view grazes it (Fresnel).
- **`dunya`: animated animals.** Sheep and deer are Quaternius's skinned, animated models (CC0): each kind has its
  own gait table, so a sheep walks (faster when it flees), a deer walks, gallops away and, standing, grazes or looks
  up by turns. The character module now dresses any walker — person or animal — from a model and its gait.
- **`dunya`: a textured terrain.** The ground is drawn by the game's own `SurfaceMaterial` (`arazi.wgsl`): grass, dirt,
  rock, snow and sand photographs (ambientCG, CC0) blended by weights the terrain's vertex colours carry, sand from the
  water line, each texture read at two scales to break up the tiling and rock read triplanar on cliffs. The material
  group's five texture slots hold the five layers — the room a surface has, with no bind group of its own.

- **A surface built from nodes: `gizmo_renderer::shader_graph`.** A `ShaderGraph` is nodes (`NodeKind`: what the fragment
  knows, the instance's `Material`, the engine's own surface, the base texture, constants, component-wise math, vectors,
  Fresnel, a checker and value noise) and links from an output to an input, `serde` so an editor can save it.
  `ShaderGraph::to_wgsl` writes the `material_surface` a `SurfaceMaterial` is built from, so a graph is lit as a
  hand-written surface is, deferred on the desktop and forward in a browser and on a phone; `Renderer::add_surface_graph`
  and `SurfaceMaterial::from_graph` build and register it. An output input nothing is linked to keeps the engine's
  material: `ShaderGraph::new()` draws the frame `MaterialType::Pbr` draws, byte for byte, on both paths. A link joins any
  two widths (a float spreads, a longer vector is cut, a shorter one padded); a loop is refused by `connect` and is a
  `GraphError` when it comes from a file.

- **The Shader Graph tab, and a graph a scene keeps.** `gizmo-editor`'s `Window ▸ Shader Graph` is a node editor for it:
  drag an output onto an input to link (a loop is refused and the status line says why), drag a linked input away to
  move or drop its link, right-click the canvas to add a node and a title to delete one, edit unlinked inputs and
  constants in place, undo and redo, save and load a `.shadergraph` (JSON), and read the WGSL it is. "Apply" puts the
  graph on the selected entities as a `SurfaceGraph` component and links them to the tab, so every edit reaches the
  viewport as it is made; "Edit selected" opens an entity's graph. `SurfaceGraph` is saved with the scene, and
  `resolve_surface_graphs`, part of every prepared frame, draws it: one surface per distinct graph, built when a graph
  is new or changed, set over a stale id a load brings, released with the last entity drawing it
  (`MaterialRegistry` slots are released, never reused); taken off, the entity draws the engine's material again.

- **A graph reads every map the material binds.** `NormalMap` (into the world, with a strength), `MetallicRoughnessMap`,
  `EmissiveMap` and `OcclusionMap` beside the base texture: a graph that builds the surface back from them and the
  `Material` node draws `Pbr`'s frame to within one level, with a ridged normal map bound and without. The output now
  keeps roughness in 0.05..1 and metalness in 0..1, as the engine's material does: a roughness of 0 linked straight in
  was a GGX lobe of zero width.

- **A material's maps are data: a scene keeps them and the editor sets them** (`Material::maps`, `MaterialDesc::maps`,
  `MaterialMaps`: the normal, metallic-roughness, emissive and occlusion maps by path, with the normal scale, the emissive
  factor and the occlusion strength). A material could name its base colour and nothing else, so a scene lost every
  other map on save and the inspector could not set one; the bind group held them and nothing said where they came from.
  The inspector has a slot for each, dropped onto from the asset browser and cleared with ×, and their strengths.
  `material_sync::rebind_changed_materials` builds a bind group again when its sources change — which also closes the
  inspector's "TODO: We need to load this texture actually via a system": a base colour dropped onto a material showed
  only if texture streaming happened to reach it. Data maps are read linear, colours sRGB, each uploaded once and
  shared (`AssetManager::load_texture_view`, `load_material`); a map that does not load is warned about and neutral.
  Texture streaming leaves a material with maps alone: its result is a bind group over the base colour alone, and would
  have taken them. **Breaks:** a `MaterialDesc { .. }` literal names `maps` (`MaterialMaps::default()`).

- **Lightmaps.** A material can carry baked light as a picture: `MaterialMaps::lightmap` (read linear, scaled by
  `lightmap_intensity`; the inspector has the slot) at the mesh's second UV set, `Vertex::lightmap_uv` — new, at vertex
  location 7, filled from glTF's `TEXCOORD_1` (which the importer used to drop) and saved in `MeshData`. The baked
  light **replaces** the ambient and the irradiance volume rather than adding to them, while lights still add their
  direct light and shadows and reflections still show: deferred (the baked diffuse goes into RT5, and a negative
  roughness tells the lighting pass, SSR and SSGI the pixel is lightmapped), forward and forward-only alike, and
  `BakedLit` takes lightmap × vertex colour. `MaterialParams::uv_scale.w` carries the strength (0 = none); the material
  bind group has an eighth entry (binding 7). Measured on a white quad under the sky alone: 103 grey; with a left-red,
  right-black lightmap (225, 126, 126) and (9, 10, 12), on every path. Tests:
  `a_lightmap_lights_the_surface_with_what_was_baked` (deferred, forward, baked-lit, saved and reopened byte for
  byte), `a_gltf_models_second_uv_set_is_where_its_lightmap_is_read`; each fails with its path's half taken out.
  **Breaks:** `Vertex` is 104 bytes (a literal names `lightmap_uv`), `assemble_material_bind_group` takes the lightmap
  view, a custom pipeline over the material layout binds eight entries. No baking tool: the lightmap is made elsewhere.

- **A lightmap baker** (`gizmo_renderer::lightmap_bake`): `LightmapBake` traces a scene's static light on the CPU into
  the picture `MaterialMaps::lightmap` reads — irradiance over π a texel, the unit the shaders' ambient is in, so an
  open floor under a uniform sky bakes exactly the sky's colour. It holds the sky (`with_sky`, the `Sky` the scene
  sets), emissive surfaces (`BakeMesh::with_emissive`: an area light is a glowing mesh), every light's bounces
  (`BakeSettings::bounces`) and the direct light and shadow of a light only the bake has (`BakeLight::baked_only`) — a
  light the scene keeps at run time adds its direct light there, so baking it too would count it twice. Direct light
  uses the shaders' falloff and spot cone; the rest is path traced over a BVH, stratified, seeded per texel, so the
  same scene bakes bit for bit on any number of threads (all cores on native, the calling thread on the web).
  Receivers are rasterised in their second UV set, edge texels sampled on the surface, islands padded
  (`BakeSettings::padding`); a receiver whose UVs were never filled is `LightmapError::NothingCovered`. A drawn `Mesh`
  is an occluder through `BakeMesh::from_mesh`. `Lightmap::save_png` writes 8-bit and returns its scale, the
  `with_lightmap` intensity. Measured: a 256×256 floor with four boxes, a panel and two lights at 128 rays a texel,
  0.27 s on 16 threads. The `lightmaps` demo bakes this way in all three modes, its hand-written formula gone. Tests:
  ten in `lightmap_bake` (the sky's colour, a box's shadow and contact darkening, a baked-only light's direct value
  against the shader's formula and its shadow, an emissive panel, a bounce, determinism, padding, the 8-bit scale).

- **An open world: `dunya`.** Endless generated terrain streamed in 100 m cells around the player (or the car they
  drive) through `open_world_chunk_system`: a heightfield collider and a mesh coloured by height and slope (grass, dirt,
  rock, snow) per cell, trees, rocks and crystals placed by the cell's own seed. Walk (`CharacterController`), get into
  one of three cars (`VehicleController`, E), cut trees and break rocks for wood and stone (F), collect fifteen crystals;
  a four-minute day and night (sun, sky, fog and clear colour from the hour, a moon at night). `dunya --test`: the
  autopilot walks three minutes and drives one — 8 crystals, wood, 135 cells loaded and 110 unloaded, never below the
  ground on foot or in the car. Writing it found: a follow camera on a body's raw `Transform` shakes the world around a
  body drawn between its steps (→ `interpolation::drawn_transform`); `arazi` steered A/D the wrong way (`steering_input`
  was positive to the left, `move_axis` positive to the right) — fixed there too; and four games (`arazi`, `jole`,
  `kayik`, `topcu`) aimed their cameras through `Transform::rotation`, which the camera did not read — closed by the
  next two entries under *Changed*.
- **`dunya`: a map, weather and sound.** A minimap top right (**M**): a second camera with a `viewport`, an
  orthographic view from 160 m over the player, north up, the world in its own colours; over it, on the UI, the
  player's heading at the centre and crystals, villages and boats placed with the map camera's own
  `world_to_screen`. The sky turns every one and a half to two and a half minutes — clear, cloudy, rain, fog — over a
  few seconds: clouds dim the sun and moon and grey the sky, fog and rain close the view, rain falls as the engine's
  GPU particles round the camera and makes the road slippery (`PhysicsWorld::weather`, which the car model's grip
  reads). Sounds are synthesised — a crystal's chime, wood's thud, stone's click, building, crafting, a finished
  job — with rain and an engine hum looping, louder with the rain, the throttle and the speed. `dunya --test` turns
  the sky to rain (0.81 ten seconds later, the road wet, 56 drops that frame) and finds the village on the map.
- **`Blip::sustained`** (`gizmo::audio::synth`): a synthesised sound that holds its level to the end instead of
  decaying, so it loops — every `Blip` faded linearly to silence, and one played with `play_looped` throbbed once a
  turn. Test: `a_sustained_blip_holds_its_level_and_loops_cleanly`.
- **A motor boat in the engine** (`gizmo::physics::BoatController`, `boat_controller_system`): throttle and rudder
  (positive turns right, the steering convention) give thrust along the hull's level forward at a propeller under
  the stern — only while the propeller is in the water, so a beached boat stays beached — a rudder that turns in
  proportion to the speed through the water, a keel that takes out most of the sideways speed, and roll, pitch and
  yaw damping; the `FluidZone` does the floating and the drag. Applied to the `Velocity` as impulses, so a game's
  `ExternalForce` (a gust) still adds. It was `kayik`'s own code; `kayik` drives the engine's now (6 / 6 gates, as
  before) and `dunya` drives the same boat. Runs where `vehicle_controller_system` does (the gameplay schedule and
  `FixedPhysics`), and is saved with a scene. Tests: `thrust_rudder_and_keel_push_the_right_way`,
  `the_system_drives_a_boat_in_water_and_not_on_land`.
- **`dunya`: lakes and boats.** The terrain has wide, soft-edged basins, and wherever the ground is under the water
  level there is a lake: one world-wide `FluidZone` up to that level (dry ground is above it, so nothing on it is in
  water), a translucent surface in every cell with water, no trees, rocks or crystals under it. The player swims (the
  character controller's swim mode), a car that drives in floats, and each lake has a boat at its shore, bow to the
  open water, boarded with **E** like a car. `dunya --test` boards the nearest lake's boat and runs six seconds at
  full throttle (57 m, riding 8–10 cm above the surface).
- **`dunya`: animals and villages.** Sheep and deer graze in herds on the grass of each cell and run when you come
  near (a sheep at 6 m, a deer at 12 m and faster), each a `gizmo::ai::BehaviorTree` over a `CharacterController`:
  flee if scared, else walk somewhere near home and graze — the walking and grazing actions fail when scared, so the
  memory selector goes back to fleeing. One cell in four, on flat ground, has a village: three shelters round a
  campfire and two villagers who wander it and turn to face you. **T** talks: the first time a villager asks for
  something (six wood, four stone…), the next time, if you have it, takes it and pays (a crystal, a campfire,
  fences); the jobs are saved. `dunya --test` goes to the nearest village, takes and finishes a job, and stands
  next to an animal (9.2 m away three seconds later).
- **Crafting** (`gizmo_app::inventory::Recipe`, `Inventory::craft`): what goes in, what comes out, all or nothing —
  nothing is spent when an input is short (`CraftError::Missing`, with what is held and needed) or the output would
  not fit in what the inputs leave free (`CraftError::NoRoom`); `check_craft` asks without making. In `dunya`:
  odun and taş make a campfire, fences, a bridge and a shelter from recipe buttons in the inventory panel, and **B**
  builds them — a translucent ghost on the ground in front (red where it is too steep), **G**/click places, **Q**
  turns. They are static boxes (a fence stops you, a shelter's roof and a bridge's deck carry you), a campfire is a
  flickering point light, and they are saved. `dunya --test` crafts all four, walks into a fence for three seconds
  (2.29 m of the 2.5 m to its face) and reloads what it built. Test: `crafting_is_all_or_nothing`.
- **An inventory** (`gizmo_app::inventory`): `Inventory`, a component of slots of `ItemStack`s (saved with the scene,
  serialisable for `SaveData`), and `ItemCatalog` (an item's name and stack size, by string key). `add` tops up stacks
  before taking empty slots and hands back what did not fit, `remove` is all or nothing, `move_stack` is a drop —
  move, merge up to the stack size, or swap. Five tests and a doc example. `dunya` uses it: a 24-slot panel
  (`Display::Grid` + `Drag` + `DropTarget`), dragging between slots, a stack dropped outside the panel lands on the
  ground and is picked up again by walking over it, and the inventory and what was taken from the world are saved.
  `gizmo-app` now asks serde for `derive` itself (it had it only through another crate's features).
- **`interpolation::drawn_transform`**: where a body is drawn this frame, for a follow camera — the raw `Transform`
  holds and jumps between steps. Test `a_follower_reads_where_the_body_is_drawn`.
- **`sinama`, an engine stress bench**: four scenes (288 stacked boxes, two trampoline cloths with balls, twelve soft
  blocks, 48 orbiting point lights with particles) with frame rate, frame time, worst frame and physics time on screen.
  Its first numbers: cloth 13.4 ms and soft bodies 15.0 ms of physics a frame against 2.8 ms for the 288 boxes — open.

- **Chess on a tablet** (`demo-android-satranc`, `scripts/android-apk.sh satranc run`). `satranc` moved into the
  `games` crate (`games::satranc::{app, self_test}`), so the desktop binary, the browser build's crate and an APK run
  one game; the desktop binary is a wrapper. For a screen with no keyboard: buttons for undo, new game and the engine
  (`ButtonBundle`, top right; a tap on one does not reach the board, `pointer_over_ui`), the font is the bundled one
  (`default_font`), and the camera pulls back on a narrow screen so the board fits held either way. Played on a Galaxy
  Tab S9 FE (Mali-G68, Vulkan — the first Mali the engine has run on; Pinbol drew there unchanged): a tap on e2 and
  on e4 played the move, the engine answered d7–d5, "Geri al" took both back. CI's Android job builds and lints it.

- **Physics is drawn between its steps** (`gizmo::systems::interpolation`). A game stepping physics at a fixed rate
  (`PhysicsPlugin`, `FixedPhysics`) on a screen faster than it held each pose for two or three frames: at 144 Hz a
  body moving evenly advanced by amounts 50 % apart from frame to frame, and `PhysicsTime::alpha`, computed every frame,
  was read by nothing — nothing kept the pose before the step. `InterpolationHistory`, a resource keyed by entity id
  (a component would have moved every body to a new archetype and changed the order the step meets them), keeps each
  moving body's pose before and after the last step; the draw blends them by the frame's coefficient and moves the
  body's descendants by the same change, writing `GlobalTransform` for the draw alone and putting it back after — on
  the render world's copy, and on the world itself in `default_render_pass`. `Transform` is never written; a body moved
  outside the step (a teleport, a rollback) is drawn where it is. `simple_scene_update` steps by the frame's own time
  and needs none. Measured, 60 Hz physics at 144 Hz, 6 m/s: the raw pose advances 0 to 0.0998 m a frame, the drawn
  one 0.0409–0.0416 (even: 0.0417). Tests: six in `systems::interpolation` — even motion through `FixedPhysics` and
  through `PhysicsPlugin`, a teleport drawn where it is, a child drawn with its body, every matrix put back, and the
  simulation bit-identical with the history and without.

- **Windows present in step with the display (`AutoVsync`) by default.** The engine built every window's surface with
  `AutoNoVsync`, for its own frame-time measurements, and a game paid for it: hundreds of frames a second for a 60 Hz
  screen, and on a laptop drawing on its NVIDIA GPU and showing through the AMD one, under Wayland, a black flash at
  random — the compositor showing a frame that had not arrived (`satranc`; the engine's own frames were read back,
  5 400 of them, and none was black; with vsync the flashes stopped). A measurement asks for uncapped frames with
  `Renderer::set_present_mode(AutoNoVsync)`, as the `render_thread` demo now does unless `--vsync`. The documented
  trigger for render-side physics interpolation (ENGINE.md, "neden yazılmadı ve tetikleyicisi ne") has fired.

- **TAA follows moving objects: it reprojects through the G-buffer's velocity.** The history was found through the
  previous view-projection alone, which knows the camera's motion and not an object's, so anything moving left a ghost
  where it had been — the "black thing coming and going" behind a sliding chess piece. TAA now reads the velocity
  target (camera and object motion, `crate::motion`): `history_uv = uv − velocity`, the jitter cancelling between the
  two unjittered projections, with the nearest surface's velocity in the 3×3 around each pixel, so a pixel an object
  has just uncovered reads its history from the floor behind and not from the object it was. A still pixel keeps 19/20
  of its history, a moving one down to 4/5 (`moved` in texels), which halves the edge ripple of a still scene without
  trailing. `TaaState::new`/`resize` take the velocity view; `update_params(queue, jitter, alpha)` lost the previous
  matrix and camera position, which nothing reads any more (`store_prev_vp` and `prev_vp` are gone). Measured: a lit
  cube crossing a dark floor, pixels off the frame without TAA 114 → 60 (velocity) → 49 (dilated); a still scene
  29 → 8 pixels changing a frame; the chess board 3508 → 62 pixels varying over a jitter cycle. Test:
  `taa_does_not_trail_a_moving_object` (fails with the camera-only reprojection or without the dilation).
  **Breaks:** the `TaaState` signatures above.
- **`GIZMO_SCREENSHOT_COUNT=n`** writes `n` consecutive frames of one run (`frame_0.png`…), which is what a flicker
  can be measured on; frames from separate runs differ in window size and timing. `CaptureRequest::path_for`,
  `is_last`; test `a_run_of_frames_is_numbered_and_bounded`.

- **TAA settles on a still scene; it shimmered along every edge.** Two sign mistakes put the jitter back into
  every frame. The current frame was "un-jittered" by reading it at `uv − jitter`, but the jittered projection moves
  the picture by `+jitter`, so that doubled the jitter instead of removing it; and the history was reprojected from
  the G-buffer position, which is the surface the *jittered* raster found, so even a still scene read its history
  one sub-pixel step off every frame — nine tenths of every pixel resampled at a shifting offset, whatever the blend
  weight (0.1 and 0.04 measured the same). Both now put the jitter back. SSGI's temporal pass reprojected the same
  way and now takes the frame's jitter too (`SsgiState::update_params(.., jitter)`, its uniform 80 → 96 bytes).
  Measured: a still scene of sunlit cubes, 490 pixels changing a frame over a jitter cycle → 29 (162 with only the
  history fixed); the chess board in its window, 16 525 → 312 a frame. Found because `satranc` shimmered. Test:
  `taa_settles_on_a_still_scene` (fails on either half of the fix); 199 desktop and 144 forward-only GPU tests pass.

- **The thirty-seventh game: chess** (`demo/src/bin/satranc.rs`). Full rules — castling, en passant, promotion (queen,
  or rook/bishop/knight with R/B/N held), check, mate, stalemate, the fifty-move rule, threefold repetition,
  insufficient material — against the file's own engine: alpha-beta negamax with a captures-only quiescence search,
  MVV-LVA ordering, material and square tables; depth 3 by default (`SATRANC_DERINLIK`), both sides with `M` or
  `SATRANC_OTO`, take back with `U`. Pieces are built from primitives under a parent (`MeshSource` + hierarchy), moves
  are tweens, squares are picked with `cursor_on_plane`. `satranc --test` checks the move generator by perft against
  the published counts — the start position to depth 4 (197 281), Kiwipete to 3 (97 862), positions 3 and 4 —
  finds a mate in one, and plays the engine against itself headless, the scene's pieces matching the board square for
  square; removing en passant from the generator turns five of the counts red. The engine needed nothing new.

- **CI's Miri job finishes again.** From `1ece8cc6` on, every run ended in the job's 45-minute limit:
  `spawns_from_many_systems_get_the_same_ids_every_run`, which the `commands::` filter reaches, spins 32 million
  iterations over 200 runs of the parallel scheduler — instant natively, hours interpreted — and the filters after it
  (archetype, blob, query, hierarchy, sparse, migration) never ran. It is a thread-order test, which Miri's one thread
  cannot exercise, so it is `#[cfg_attr(miri, ignore)]` with that reason; every filter of the job was run locally
  under Miri (Tree Borrows) and all pass, about five minutes in all.

- **Depth of field's blur has a shape** (`DofBlur`, on `PostProcess::dof_blur` and, for a camera without one,
  `Renderer::dof_blur`): `Bokeh { blades, rotation }` — round (blades 0, the default and the look DoF always had) or an
  iris polygon, each gather tap pushed out to `cos(π/n) / cos(angle from the side's middle)` — or `Gaussian`, every tap
  weighted `exp(−4.5 r²/R²)`. One `vec4` appended to `PostProcessUniforms` (176 → 192 bytes). Measured on a bright
  square 16 m out of focus on black: the gaussian keeps 4× the light near the middle (10.6 against 2.7, linear), a
  hexagon turned a whole side draws the same frame byte for byte, half a side 24000 apart, round ignores the turn.
  The editor's Depth of Field section sets it, and the aperture and farthest-distance fields added on 2026-11-07,
  which had no slider until now; `PostProcess::clamped` bounds them too. The `depth_of_field` demo cycles the shapes
  with `B`. Tests: `depth_of_fields_blur_has_the_shape_it_is_given` (GPU; fails with the polygon or the weight taken
  out of the shader) and `the_panel_sets_the_lens_and_the_blurs_shape` (headless editor).

- **A model without a second UV set is a lightmap receiver too.** An entity drawn from a `MeshSource` — a glTF with no
  `TEXCOORD_1`, an OBJ, a primitive — that carries a `LightmapReceiver` is drawn from a copy laid out for its lightmap:
  the asset loader reads the source's vertices on the CPU (`AssetManager::source_vertices`: a primitive's data, the glTF
  read again through the import's own vertex assembly, `gltf_primitive_vertices`, an OBJ decoded), unwraps them at the
  receiver's resolution and uploads them once per key and resolution (`AssetManager::receiver_mesh`), before the
  entity's first mesh or in place of a plain one it already has. `AssetManager::receiver_vertices` is the one rule both
  the upload and a bake read, so the UVs drawn are the UVs baked; the unwrap is deterministic, so a scene that saves
  only the `MeshSource`, the `LightmapReceiver` and the material's lightmap path reopens drawing the map where it was
  baked. A source that will not lay out is warned about once and drawn as it is. `bake_lightmaps` says
  `BakeWorldError::NotLoaded` for a receiver the loader has not reached yet (no mesh, or its plain one) instead of
  leaving it out. To read primitives on the CPU, the torus, sprite quad and inverted cube have data functions like the
  rest (`PrimitiveShape::data`). Tests: `a_sources_vertices_on_the_cpu_are_the_ones_uploaded` (every primitive key, bare
  and with numbers, and a glTF sub-mesh, corner for corner), `a_receiver_is_drawn_with_the_uvs_its_lightmap_is_baked_at`
  (a primitive and a one-UV glTF, before their first mesh and after; fails with the loader's rule removed), and
  `a_receiver_from_a_mesh_source_bakes_after_the_loader_lays_it_out`, all on the noop backend.

- **Lightmap UVs made for a mesh** (`gizmo_renderer::lightmap_uv::unwrap`, `MeshData::with_lightmap_uvs`). Triangles
  sharing an edge and facing within `max_angle` (66°) of a chart's first grow into one chart; each is projected along
  that triangle's normal (none is turned over), split again at half the angle if it still lies over itself (a curling
  strip, checked on a grid of strict-inside points; down to single triangles), turned to its smallest rectangle (rotating
  calipers on the hull), and packed in rows on whole texels, `padding` texels apart, at one texel density over the mesh —
  the largest that fits the resolution, or `UnwrapError::DoesNotFit`. `bake_lightmaps` lays out a receiver made in
  code (`MeshData`) that has no second UV set at the receiver's resolution and gives the entity the new `MeshData`, which
  the loader uploads; it now returns `BakeWorldError` (the bake's error, or `CannotUnwrap`), and changes the world only
  after every file is written. **Fixed in the baker on the way:** a ray around a smooth normal that started into the
  surface was counted as black, so every curved surface baked dark — a lone sphere under a uniform sky 15/16 of the sky
  at 16 rays; it is mirrored up through the face's plane now. Tests: seven in `lightmap_uv` (a cube's six charts of one
  density inside the padding, a cylinder's charts the padding apart, a sphere and a self-overlapping spiral with no texel
  covered twice, the errors, and an unwrapped sphere that bakes the sky over every chart — the one that found the dark
  rays), and `a_receiver_made_in_code_is_given_its_uvs`. **Breaks:** `bake_lightmaps` returns `BakeWorldError`.

- **A scene's lightmaps baked from its world in one call** (`gizmo::lightmap::bake_lightmaps`, native). An entity with a
  `LightmapReceiver { width, height }` (saved with the scene) is baked, its PNG written to a directory and its
  material — `Material` and `MaterialDesc` alike — set to draw it, with the intensity. Everything drawn that casts takes
  part, in its material's albedo and emissive: hidden meshes, `ShadowCasting::Off` and (under `physics`) bodies that are
  not static are left out, since a moving body's shadow would stay where it was baked. The scene's directional, point
  and spot lights are placed by their transforms and give only their bounces — they light directly at run time. Entities
  are placed where they are now, through their parents, so a scene baked before its first frame is right. A file is
  named by its entity and the picture's hash, so a bake that changes the light is not hidden by the texture cache. To
  make it possible a `Mesh` keeps its normals and second UV set on the CPU (`Mesh::cpu_lightmap`,
  `Mesh::lightmap_vertices`) — only a mesh that has a second UV set, 20 bytes a corner — and
  `BakeMesh::from_mesh` bakes onto it. Tests: five in `gizmo::lightmap` on the noop wgpu backend, so CI runs them (the
  map written and named by the material; what casts no shadow and moving bodies left out, each failing with its rule
  removed; a receiver without UVs an error; the scene's lights bounce only), and
  `a_mesh_with_a_second_uv_set_keeps_it_for_baking` (flat and indexed). **Breaks:** a `Mesh { .. }` literal names
  `cpu_lightmap`.

- **A `Material` made in code draws the maps set before its first frame.** `rebind_changed_materials` took a material
  it saw for the first time as it was, so `Material::new(white)` with `maps.lightmap` set kept a bind group without
  the map and drew unlit. A `Material` records which maps its bind group was built from (a description and the glTF
  loader say so, `Material::mark_maps_bound`; `Material::new` says none), and one whose `maps` differ is built again on
  first sight. Test: the in-code quad in `a_lightmap_lights_the_surface_with_what_was_baked`, which fails without it.

- **Systems that take `Commands` spawn the same ids on every run.** `Commands` declared only a read of the command
  queue and the entity-id allocator, so two systems using it shared a batch, and the order their commands were
  queued — and the ids their spawns reserved — followed rayon's threads: eight spawning systems gave other ids on
  the second of 200 runs. Spawned ids decide the order bodies enter the physics world, so a game spawning from two
  systems did not replay. It now declares a write of both: two systems with `Commands` run one after the other, in
  the schedule's order, each still in parallel with systems that have none
  (`spawns_from_many_systems_get_the_same_ids_every_run`). **Changes:** fewer systems share a batch.

- **Dependencies brought up to date, and why egui stays at 0.36.** wgpu/naga 30.0.2 (Vulkan swapchain fence fix,
  WebGPU adapter-failure panic fix), wide 1.7.1, pollster 1.0, criterion 0.8.2 in the two crates still on 0.5
  (`gizmo-engine`, `gizmo-math`; `std::hint::black_box` replaces the deprecated `criterion::black_box`), ron 0.12 in
  `gizmo-core` (the last crate on 0.8), transform-gizmo-egui 0.11. **egui 0.37 is not taken**: `egui_dock` 0.21.1,
  its latest, and transform-gizmo-egui 0.11 both require egui ^0.36, so dependabot's grouped bump (#24) put two egui
  versions in the graph — the reason its CI failed. Waiting on an `egui_dock` release.

- **The water runs on the game's clock.** The GPU fluid stepped once for every frame drawn, so it ran on under ⏸,
  ignored `set_time_scale` and went twice as fast at 120 Hz as at 60. `GpuFluidSystem::advance` spends the clock's
  `dt` in whole steps of `FLUID_STEP` (1/60 s, also the solver's `dt`, which was 0.016), carrying the remainder and
  dropping past eight steps, as the GPU bodies already did; a world with no clock steps once. The remainder is saved
  in `FluidState`, so a scene saved part way through a step reopens owing the same part.
  `the_water_runs_on_the_games_clock`: still under pause, and a frame of 1/30 s is two of 1/60 s bit for bit.
  `PhysicsTime::set_accumulator` puts owed time back.

- **The water lifts what stands in it** (`FluidInteractor::buoyancy_factor` was read by nothing). Each frame the
  fluid pass counts, per interactor, the particles in the shell around its shape (`GpuFluidSystem::count_wetting`,
  an integer count on the GPU, from the water as it is) — how much of it the water is against — and gives its body
  an `EnvironmentForce`: the factor × its weight × that share upwards, and a drag of 2/s × mass × velocity × share.
  `EnvironmentForce` is new in `gizmo-physics-rigid`: the engine's push from a body's surroundings, added to the
  game's `ExternalForce` on every step rather than written over it, and saved like it. A body that leaves the water
  or its interactor has its push taken off. `the_water_lifts_a_body_as_much_as_its_buoyancy_says`: balls of factor
  0, 1 and 3 in one pool end on the floor, between, and floating at the surface; fails with the force not applied.
  `an_environment_force_adds_to_the_games_force`.

- **The scene's fluid is the fluid that runs, its water is saved, and the solver is deterministic** (decided
  2026-11-14). `FluidSimulation` steered nothing — the inspector was its only reader — and whether any fluid ran was
  `Renderer::fluid_enabled`, set by two demos. Now:
  - **`Renderer::fluid_enabled` is gone.** The frame preparation (`fluid_scene_system`, in `prepare_frame`) gives the
    GPU solver the scene's `FluidSimulation`, and no fluid without one. `FluidSimulation` is reshaped to the PBF
    solver's real dials — rest density, relaxation ε (was a constant 600 in the shader), viscosity, XSPH, vorticity,
    surface tension, cohesion, iterations (was a constant 6), gravity, particle radius (mass and grid follow), box,
    particle count; the SPH `pressure_multiplier` and the unused `gas_constant` slot are gone. A new box, size or
    count lays the water out at rest on the floor of its box, rebuilding the neighbour grid for the box.
  - **`FluidInteractor` reaches the solver from its transform**: `shape` (`FluidShape::Sphere`/`Box`) and
    `buoyancy_factor`; the solver's slot and the velocity the game had to fill are gone (the velocity is the body's
    `Velocity`, or how far it went). `gpu_fluid_coupling_system` is removed — `fluid_rigid` gives its bodies
    interactors.
  - **The water is saved.** `FluidState`, beside the `FluidSimulation`, reads the particles from the GPU at the
    moment it is serialised (positions, velocities, phases), and a reopened scene's water goes on from there.
  - **The solver was not deterministic**: its position correction and velocity update wrote in place while each
    particle's neighbours were still reading, so two runs from one state were 1.3 mm apart after one step and 70 cm
    after 36. They now write a scratch buffer that commit passes copy in; bit for bit.
  Tests: `a_fluid_simulation_is_the_fluid_that_runs`, `a_fluid_interactor_pushes_the_water_out_of_itself`,
  `the_same_water_stepped_twice_goes_the_same_way`, `the_water_reopens_where_it_was_and_goes_on_the_same` (exact),
  each failing with its piece taken out. **Breaks:** `Renderer::fluid_enabled`, `FluidSimulation`'s fields,
  `FluidInteractor`'s fields, `gpu_fluid_coupling_system`, `FluidParams::{gas_constant, viscosity}` (now
  `relaxation`, `_reserved`). `scene_fidelity`: nothing open.

- **A UI is saved as it stands, and is used the same way after a reopen** (decided 2026-11-14). No UI component was
  registered: a saved menu came back as named entities with no boxes, colours or controls, and the editor's ⏹ emptied
  every UI a game built in play. All twenty `gizmo-ui` components and `LocalizedText` are now in
  `full_scene_registry` (`gizmo-ui` gains `serde`): the tree and its look, the boxes the last layout gave it (`Node`,
  laid out again the next frame), and each control's value — a slider's, a switch's, a list's selection and whether it
  is open, a scroll's offset and the slide a flick left it with, what was typed and whether the field has the keyboard,
  a `UiTween` where it had got to. **Not** the pointer's: a drag, a held thumb or stick, a press, a click and this
  frame's "changed" are a gesture under way and come back at rest — brought back held, the first frame would let go of
  them and drop or click something. `Interaction` and `Clicked` were on the "not saved" list as pointer state; the
  component is what makes a node answer the pointer, so a reopened button could never be clicked again. They are saved
  as being there (`Interaction` reads `None`, `Clicked` `false`). `crates/gizmo/tests/scene_ui_fidelity.rs`: a menu
  reopens laid out box for box with every value, a tween goes on frame for frame, a reopened switch and slider answer
  the pointer, and a drag and a press saved under way let go of nothing; `a_ui_draws_the_same_after_a_save_and_reopen`
  draws a panel byte for byte. Each fails with its registration taken out (Interaction, Clicked, Node, Dropdown,
  Scroll, TextInput, UiTween, Slider, UiTransform) and with a gesture saved. `VirtualStick` gains a `Default` (60 px).
  `scene_fidelity`: 2 open — the GPU fluid's two, which wait for the fluid to be driven by them.
  Also: the render world's copy test now lists `IkChains` as prepared (the IK pass bends the skeleton the draw reads);
  the previous change left it red.

- **Inverse kinematics is applied by the engine, and saved** (decided 2026-11-14). The solver existed and
  `TwoBoneIkChain` held its parameters, and nothing applied either: the component's docs told the caller to write the
  joint rotations back themselves, nobody did, and no scene could hold one. Now an `IkChains` on a skeleton's entity
  lists `TwoBoneIkChain`s — the tip bone **by name** (its parent and grandparent are the chain, the lengths the
  skeleton's own), the target and the pole as **world points**, a weight — and the frame preparation
  (`apply_ik_chains_system`, in `prepare_frame`) bends the drawn pose after both animation drivers and before bone
  attachments, so a sword in a reaching hand goes with it. The bend is computed afresh each frame from the animated
  pose (`gizmo_animation::ik::apply_ik_chains`), which stays as the animation wrote it, so a weight below one does not
  creep toward the target. A tip bone the skeleton has not got is said once. `IkChains` is in `full_scene_registry`.
  `an_ik_chain_bends_the_limb_and_a_reopened_scene_bends_it_the_same` draws a strip nothing animates straight, bent,
  and bent again after a reopen byte for byte; it fails without the pass, with the pass after the attachments, without
  the registration, and with the bend written into the animated pose. **Breaks:** `TwoBoneIkChain` is no longer a
  component and lost `upper_len`, `lower_len` and `solve` (no user had it); `solve_two_bone_ik` is unchanged.
  `scene_fidelity`: 121 components, 22 open — the GPU fluid and UI.

- **Tweens and animation state machines are saved where they had got to.** `Tween` keeps the start it took, the time
  spent and the delay left, so a door half way open goes on along the same eased path after a reopen
  (`a_tween_goes_on_along_the_same_path`, compared frame by frame with the original). `AnimationStateMachine` keeps its
  graph, its state, its playhead, a cross-fade in flight and triggers not yet read; its clips are the model's, as an
  `AnimationPlayer`'s are, and `resolve_gltf_models` gives them back — to the machine, without adding a player that
  would fight it for the skeleton. `a_state_machine_reopens_in_the_middle_of_its_blend` draws a model a quarter of the
  way through a blend, saves it, and draws it again byte for byte from a fresh renderer and world; it fails with the
  registration taken out, with the clips not given back, and with the blend left out of the file.
  `scene_fidelity`: 121 components, 23 open — `TwoBoneIkChain` (next: applied by the engine), UI.

- **Behaviour trees are data: saved mid-run, and edited in the inspector** (decided 2026-11-14). A tree held closures
  (`Box<dyn BtNode>`), so a scene could not keep one: a save dropped every agent's behaviour, and the editor's ⏹ —
  which restores the world from a snapshot — emptied every agent it had; `Clone` gave an empty tree. Now:
  - **`BtNode` is an enum**: `Sequence`, `Selector`, `Inverter`, `Succeeder`, `Repeat` (a count, or forever), `Wait`
    (seconds of `dt`), and leaves that **name** what they do, `Action("chase")` / `Condition("sees_player")`. The
    running state — a composite's current child, a repeat's count, a wait's elapsed time — is part of the data, so a
    tree saved halfway through a wait finishes it after the reopen. `BtNode::reset` starts one afresh.
  - **`BtLibrary`**, a resource the game fills once (`with_action`, `with_condition`): what each name means. A leaf
    naming nothing it holds fails, with one warning per name; `BehaviorTree::unresolved` says which, without ticking.
    What a leaf remembers between ticks belongs in a component, which is saved — not in the function, which every
    tree naming it shares.
  - **The inspector draws the tree as a tree**: every node's kind (convertible, keeping its children or its name),
    a leaf's name from the library's list, a wait's seconds and a repeat's count; nodes added, moved and removed;
    while the game runs, the step a sequence is on and how far a wait has got; a leaf the library lacks marked in
    red. ➕ adds a tree, 🗑 removes it.
  `BehaviorTree` is registered for scenes; `a_behaviour_tree_goes_on_from_where_it_was` fails with the registration
  taken out, and with a wait's progress left out of the file. **Breaks:** `Action::new(closure)`,
  `Condition::new(closure)`, `Sequence`/`Selector`/`Inverter` structs and the `BtNode` trait (a custom node is a
  registered action now). Nothing outside `gizmo-ai`'s tests used them.
  `scene_fidelity`: 121 components, 25 open — the GPU fluid, animation, UI.

- **Scene fidelity: physics and play are saved, and go on after a reopen the way they were going.** A scene saved in
  the middle of play — a file, or the editor's ▶/⏹ snapshot — kept the bodies and lost what drove them:
  - **How bodies behave:** `PhysicsMaterial` (the per-entity override of a collider's material), `ExternalForce`,
    `KinematicTarget`, `Breakable` (its health too — damage taken before a save still counts).
  - **Who moves:** `CharacterController`, `VehicleController` (wheels, tuning, drivetrain, gear; a wheel's last ground
    hit is not saved, the next raycast finds it), `Oxygen`.
  - **Soft bodies:** `Cloth`, `Rope`, `SoftBodyMesh`, every node where it was and how fast.
  - **Gameplay helpers:** `Timer`, `DespawnAfter`, `DespawnBelowY`, `Spin`, `FpsLook`, and an `AutoBoxCollider` not yet
    resolved (a scene saved before its first frame).
  `tests/scene_physics_fidelity.rs` checks each **by what happens next**: run, save mid-motion, reopen, keep running —
  the bouncy ball bounces, the pushed body accelerates, the car drives on, the cloth swings on node for node with the
  original. Each test was checked to fail with its registration taken out.
  - **`CollisionLayer` is no longer a component** (**Breaks** `add_component(e, CollisionLayer { .. })`): it lives in
    `Collider::collision_layer`, the only place the pipeline reads it, and attached on its own it changed nothing — so
    saving it would have kept a setting never in effect. Nothing in the workspace attached it.
  - **Not saved, with why:** `FluidParticle` and `FluidPhase` mark a slot of the GPU fluid buffer, whose particles are
    never read back. `FluidSimulation` and `FluidInteractor` stay open: nothing in the engine drives the GPU fluid from
    them yet (the inspector reads the first, the fluid demos the second), and saving a knob that steers nothing would
    read as a closed gap.
  `scene_fidelity`: 121 components, 26 open — the behaviour tree, the GPU fluid, animation, UI.

- **Scene fidelity: everything seen is saved.** The rest of the class, each with a reopen test that each piece taken out
  breaks:
  - **Atlases packed from named images** (`Renderer::load_sprite_atlas_named(names, filter)`), named `atlas:` and their
    members; a reopen packs the same images into the same regions, packing depending on their sizes alone.
  - **Decals**, as `DecalDesc` — the texture by name, the tint — kept by `sync_decals`, a decal built back from it.
  - **LOD groups**, as `LodGroupDesc` — each level's mesh by its key, its distance, the crossfade — kept by
    `sync_lod_groups`, the meshes built back with `AssetManager::mesh_from_source` (the asset loader's own, now shared).
    A group with a level no key builds is named by the studio at a save, as such a mesh is.
  - **Cameras drawing into a texture**, as `CameraTargetDesc` (the size), the texture made again by
    `sync_camera_targets`; the reopened target holds the saved picture texel for texel. A material sampling a target's
    view is a reference between two things a scene holds, and is not covered yet.
  `scene_fidelity`: 122 components, 45 open — physics and play, animation, UI.

- **Sprites and tilemaps are saved, in their images** (by name, as faces are). An image is named by its path and its
  sampling (`sprite::ImageName`): the path for `load_sprite_image_file`, or what `Renderer::load_sprite_image_named(name,
  bytes, filter)` was given. `Sprite::image_name` and `Tilemap::tileset_name` carry it, `sprite_sync::sync_sprite_images`
  keeps them naming the image drawn and gives one read from a scene its image back (`Renderer::sprite_image_by_name`:
  loaded, embedded bytes, then the file); `SpriteImageId::UNRESOLVED` is what it holds until then (placeholders moved one
  down to leave it free). A world sprite from a file, an embedded sheet stepping frames and a nearest-sampled tilemap
  reopen as the saved frame; each registration taken out, or no resolving, breaks it. Atlases are the next piece.

- **Text is saved, in its faces** (decided 2026-11-14: by name). A `FontId` is an index into one run's font library;
  every face now has a name — `"default"` for `Renderer::default_font` (portable: not the path of whichever system face
  a machine had), the path for `load_font_file`, or what `Renderer::load_font_named(name, bytes)` was given (use the
  asset's path, as an embedded texture is named, and both the game and the editor find it). `Text::font_name` and each
  span's carry it, `text_sync::sync_text_fonts` keeps them naming the face drawn and gives a text read from a scene its
  faces back (`Renderer::font_by_name`: loaded, `"default"`, embedded bytes, then the file). `default_font`'s second
  call is the first one's face, where each call loaded another. A world label, a line with a part in an embedded face and
  a half-typed line reopen as the saved frame; a wrong face found, or none, fails it.

- **An entity with a `Transform` and no `Mesh` gets its world position after a load.** `ensure_global_transforms` gave
  a `GlobalTransform` only to entities with a mesh, and a scene does not save one (it is derived), so a world label, a
  sprite, a light or a probe read from a file had a place and no world position — a world `Text` was skipped as
  unplaced. Every `Transform` gets one now.

- **Scene fidelity, first batch: what is seen is saved.** `IsHidden`, `ReflectionProbe`, `PlanarReflection`, `Occluder`,
  `Wireframe`, `WireframeColor`, `NoWireframe`, `CameraShake`, `ColorTween`, `SpriteAnimation`, `Typewriter` and
  `LocalizedLabel` are scene data (`Aabb`, `Ease` and `Repeat` are `serde` for it); the facade's own components go
  through `gizmo::full_scene_registry` / `scene_registry_for`. A scene with a mirror floor, a probe a metal ball reflects,
  a wireframe, an occluder and a hidden cube reopens as the saved frame, and the occluder hides as much; each
  registration taken out breaks it (149 to 2976 pixels, or the hidden count). `gizmo-studio/tests/scene_fidelity.rs`:
  119 components, 51 open.

- **A soft-deleted entity is not saved.** The editor marks a delete and sweeps it seconds later; a save in between
  wrote it, and the marker not being scene data, it came back undeleted.

- **A reopened scene's colour tweens are where they were saved, not a frame behind.** `prepare_frame` advanced the
  frame's clocks before it made the materials a loaded scene describes, so a tween over a material not made yet
  skipped that frame — after a reopen or a ⏹, every colour tween ran a frame late (4622 of 16384 pixels in the test).
  Described materials are made first now.

- **A material over a texture it does not name keeps it through a save.** `Material::new(renderer.load_texture(path)?)`
  and a material over `create_uv_debug_texture` or `create_checkerboard_texture` named no texture, and were saved
  untextured: they reopened white. The bind group says which texture it is (`AssetManager::texture_source_of`, a file's
  path or UUID, or a generated texture's name), and the first frame that sees such a material names it
  (`material_sync::rebind_changed_materials`), without building anything again. A generated texture's name
  (`AssetManager::UV_DEBUG_TEXTURE`, `CHECKERBOARD_TEXTURE`) is made again on load rather than looked for on disk, is
  not streamed, and is not reported by the export audit as a missing file.

- **Geometry made from points is scene data** (`MeshData` is saved, decided 2026-11-14). It was "the game's to make
  again", and that was true of a save and not of the editor's own loop: ▶ snapshots the scene and ⏹ re-creates what
  play destroyed from that snapshot, so a breakable or a pickup built from points came back with no geometry. A scene
  stores a `MeshData` as one list per vertex channel and leaves out a channel every vertex holds at its default; it
  reads back to the bit, and a damaged one is an error. Cost, measured in release: half a millisecond per thousand
  vertices to capture or restore (59 400 vertices: 29 ms and 36 ms). `SimpleApp::spawn_textured_convex_extrusion` and
  `spawn_textured_ring_extrusion` spawn `MeshData` and collide as their shape — the solid's convex hull, and one hull
  per slice of a ring so its hole is a hole — where both had a unit sphere for a body whatever the outline; mismatched
  ring outlines are refused instead of indexing past the shorter one. What still cannot be saved (a mesh put straight
  onto the GPU from points) is named in the studio's console at a save and at ▶ (`mesh_sync::undescribed_meshes`).

- **A model's clips edited in the timeline are the scene's** (`gltf_model::GltfClipEdits`, decided 2026-11-14). The
  timeline edits an entity's own copy of its clips; a reopened model read them from its file again and the edits were
  gone. While a model's player plays other clips than its file's, `sync_clip_edits` keeps them beside it for the save,
  and a reopened model plays them; an undo back to the file's clips takes them away. The file is never written: another
  scene may use it, and it may be someone else's asset. The skeletal clip types are `serde` and `PartialEq` for it.

- **Shapes built in code survive a save and a reopen** (`mesh_sync::describe_meshes`). The spawner helpers,
  `SimpleApp`'s shapes and a game's own `AssetManager::create_sphere(..)` hand an entity a GPU `Mesh` and no
  `MeshSource`, so such an entity saved as a transform with nothing to draw. Every builder now names its mesh with all
  of its parameters (`sphere_0.5_20_20`, `cylinder_0.25_2_24`, `torus_1_0.25_24_12`, `sprite_quad_2_1`; the cylinder,
  cone, torus, capsule, sprite quad, tetrahedron and frustum names lacked some), `AssetManager::primitive_mesh` builds
  any of them, and the name becomes the entity's `MeshSource` — and follows the mesh when it is swapped. A mesh made from
  points in code (an extrusion, a `MeshData`) has no such name and is left as it was. The studio's export audit asks the
  same parser which keys are generated rather than files.

- **A paused game's playhead, moved, moves the pose.** Skeletal clips and state machines were evaluated only on a clock
  that ran (`dt > 0`), while the editor's ⏸ holds dt at 0 and its timeline scrubs `AnimationPlayer::current_time`:
  scrubbing a paused game changed nothing on screen. They are evaluated every prepared frame now; at dt 0 a player's
  time stays where it is and only its pose is computed. Sprite-sheet animation still rides the running clock.

- **An animated, skinned glTF model keeps its skeleton, its clips and its place in them through a save and a reopen.**
  A skeleton is a GPU buffer and a clip table is the file's data; neither was saved or rebuilt, and the player was not
  saved either, so a reopened character stood in its bind pose and never moved. The model's root carries
  `gltf_model::GltfModel` (its file, saved), `AnimationPlayer` is saved without its clips (`#[serde(skip)]`), and
  `resolve_gltf_models`, part of every prepared frame, gives a reopened model its skeletons (on the root and on each
  skinned mesh, found by `MeshSource`) and its clips back from the file, imported once per path
  (`AssetManager::gltf_scene`). A model held half way through its clip reopens in the same pose, byte for byte, on
  both paths.

- **A texture handed to the material builder is read blended, not as hard texels.** `AssetManager::material()`'s
  shared default sampler was nearest for magnification, minification and mips, while a texture loaded by path and a
  glTF texture with no sampler are read linear and mipmapped: a material built with the builder and no sampler of its
  own shimmered at a distance and showed square texels up close. It is tiled, linear and mipmapped now. **Looks
  change** for such materials. Found because a reopened glTF model read through it: a linear model came back with
  4608 of 16384 pixels changed.

- **A glTF model's sampler is data** (`MaterialMaps::wrap_u`, `wrap_v`, `mag_filter`, `min_filter`: `TextureWrap`,
  `TextureFilter`), so a pixel-art model read nearest is read nearest after a reopen, and an inspector edit keeps it.

- **A glTF model survives a save and a reopen.** A model dragged into the editor saved with no `MeshSource` — the
  spawner gave its meshes none — and its texture named `gltf_tex_base_0`, which is no file and was shared by every
  model's first material: it reopened with no geometry, and with a white material had there been any (the scene
  format's own docs listed it as a known asymmetry). Each primitive now names its mesh's cache key, and each image of
  a model is named `gltf:<file>#<image>` (`asset::loaders::gltf_image_key`), so a glTF material's base colour and maps
  are data: `AssetManager::load_texture_view` finds them, importing the model again when this run has not read it. The
  reopened frame is the saved one byte for byte, on both paths, whether the material or the mesh loader reaches the
  file first. `MaterialMaps` carries the UV transform (`KHR_texture_transform`); a glTF `emissiveFactor` with no
  emissive texture is the material's `emissive`, which every lit path adds. Exports ship the model a `gltf:` texture
  names and every map a material names.

- **The Shader Graph tab's "Apply" is undoable from the scene** (`EditorAction::SurfaceGraphsChanged`, each entity's
  graph before and after): Ctrl+Z takes the graph off the entities it was applied to, or gives them back the one they
  had. The edits that follow an Apply are not recorded there; they follow the tab's graph, which has its own undo.

- **The local lights' shadows and the spots' cookies in a browser and on a phone.** The forward-only path drew the sun's
  shadow alone. A point, spot or rectangle light that casts (`casts_shadows`) casts there now, and a spot's cookie
  shows: its lit shaders read the layers and the cookies through group 0's bindings 11–13 (`LOCAL_LIGHT_MAPS`, placed by
  `LOCAL_LIGHT_MAP_GROUP` / `LOCAL_SHADOW_TEXTURE_BINDING` / `COOKIE_TEXTURE_BINDING` / `COOKIE_SAMPLER_BINDING`, which
  put them in the shadow group on the desktop), with **one tap** a light (`local_shadow_tap`: the desktop's lookup,
  pushed off and biased alike, unfiltered), built in only while a frame draws a local light's layer or a spot's
  cookie (`SceneState::set_forward_local_light_maps`). Its layers are 512² there (`LOCAL_SHADOW_RES`; 1024² on the
  desktop), 1 MiB each, 6 for a point light. `ShadowSettings::forward_only` turns them off with the sun's. The local
  layers and the cookie array are a texel on **both** paths until a frame draws a layer or a game registers a cookie
  (`LocalShadowMaps::placeholder`, `CookieTextures::placeholder`, `SceneState::ensure_cookies`): the desktop held 4 MiB
  and 2 MiB of them from the start. Bindings 11–13 are the forward-only path's alone — the desktop's deferred
  lighting layout would hold 17 sampled textures with them, one past WebGPU's 16. The shadow tests that path skipped as
  drawing none run there now — its GPU suite runs 119 where it ran 100 — a point light casting every way, two lights
  two shadows, a caster off screen into the frame, a cookie the right way round, nothing shadowing itself; five stay
  the desktop's, three measuring how a light's size softens its shadow, which one tap does not, and two the deferred
  pass's contact shadows. `every_local_light_casts_when_it_asks` reads 564–584 pixels across its five layouts there
  (6 apart on the desktop). Measured on an Adreno 618 — Nişancı, portrait, a casting point light 3 m over its floor
  for the measurement, 20 readings a build, in turn: it builds and draws (the compiler takes the new code); drawing the
  light's six 512² layers costs nothing that shows (52.6 fps drawn and unread against 52.2 without them), and reading
  them under a floor that fills the screen about 2.8 ms (45.7). The same game without a casting light reads as before
  (88 against 86.7 and 96.6): its pipelines are what they were.

- **The sun's shadow in a browser and on a phone.** The forward-only path drew no shadow map at all. It draws the sun's
  shadow now as a phone can afford: **one cascade** over the whole range (`csm::CASCADES_DRAWN`; 2048², one layer, 16 MiB,
  allocated the first frame that draws it), drawn through the same caster pipelines, and read by its lit and baked-lit
  shaders at a coordinate worked out **per vertex** with **one tap** (`SUN_SHADOW_PER_VERTEX`: `sun_shadow_coord`,
  `sun_shadow_tap`), through group 0's bindings 9 and 10 (`SUN_SHADOWS`;
  `SUN_SHADOW_GROUP`/`SUN_SHADOW_TEXTURE_BINDING`/`SUN_SHADOW_SAMPLER_BINDING` place them there and, on the desktop, in the
  shadow group), built in only while a scene has a sun whose cascade a frame draws (`SceneState::set_forward_sun_shadows`).
  On by default, as the desktop's; `ShadowSettings::with_forward_only(false)` turns it off there. Measured on an Adreno
  618, Nişancı with its floor filling the screen: about 104 fps without it, 90 with it — and 39 drawn as the desktop draws
  it (four cascades chosen per pixel, filtered 3×3), 63 with a single tap from four, 72 from a fixed one; the cascades
  themselves cost about 1 ms. It covers 40 m by default there (`SHADOW_DISTANCE`), where its texels are about 4 cm:
  over the desktop's 100 m they were 10 cm and a crate's shadow stepped at its edges, and 40 m read 100.6 fps against
  98.9 over 100 m — nothing. **Found on that phone:** its compiler crashed
  building any pipeline with the sun's shadow in, because `sun_shadow_visibility` handed the cascade's matrix on to
  `shadow_grade`; `shadow_grade` takes the two projected points now, and `no_web_shader_hands_on_a_matrix_parameter` holds
  every web shader to it. `SceneSetupInputs::shadow_maps` is `sun_shadow_maps` and
  `local_shadow_maps`: that path draws no local light's layer. A game's own surface casts there too (its caster pipeline
  is built on every path) and `ShadowCasting::Only` keeps its shadow. The floor beside a cube under the sun reads 64.23
  against 197.98 open there, 63.15 against 198.08 on the desktop.

- **Contact shadows for every light.** `PointLight`, `SpotLight` and `RectLight` have `contact_shadow_length` and
  `with_contact_shadows`, as `DirectionalLight` has, and a fill or rim directional light takes its own: the lighting pass
  marches toward each light that asks — never past it, whether the light casts a map or not — through the same march as
  the sun's (`contact_shadow` takes its reach). The length rides the light's shadow entry, millimetres in bits 8–23 above
  its layers (`LocalShadows::with_contact_shadows`, `local_shadows::{LOCAL_SHADOW_FIRST_MASK, CONTACT_SHADOW_SHIFT}`).
  A 1 cm step lit by a point light or a spot 15° up and casting no map takes 448 pixels of contact shadow; an inspector
  row on each light.

- **A local light's shadow is as soft as its source is large.** A sphere-sourced point or spot light (`source_radius`),
  a tube and a rectangle light throw a penumbra as wide as their size and the gap between caster and receiver make it —
  percentage-closer soft shadows, as the sun's angular radius gives the sun's. A point source keeps its sharp edge. The
  local layers draw every caster by both faces for it (a closed mesh's back faces put the blocker at its far side), and
  each filter tap compares against the receiver's own plane, taken from the pixel's neighbours.
- **A shadow pass draws the casters in its own frustum**, not every caster of the frame (`gizmo_renderer::shadow_culling`):
  a batch's instances are put in spatial order and cut into runs of 64 with a box each, and each cascade and local layer
  draws the runs it meets — in the game and the editor viewport alike. On 2 500 objects under 16 shadowed spots and the
  sun, shadow instances 50 020 → 13 607 and the frame 23.0 → 14.1 ms, every frame byte for byte the one drawn without it.
- **How many shadow passes a frame records, and what they draw**: `RenderStats::shadow_passes` (the sun's four cascades
  when there is a sun, one per local shadow layer) and `shadow_instances`, each with a row in the editor's viewport
  overlay.

- **Every local light casts shadows, when it asks to.** `PointLight`, `SpotLight` and `RectLight` have
  `casts_shadows` (and `with_shadows()`; off by default, `#[serde(default)]`), and so do `PointLightBundle` and
  `SpotLightBundle`. The lights that cast share one depth texture array (`gizmo_renderer::local_shadows`): a spot whose
  cone is no wider than 80° takes one layer down it, a point or rectangle light — or a wider spot — six, a cube around it.
  Layers go to the lights in the frame's rank order until 32 are spent, and the array grows to what a frame asks for. Both
  lit shaders look a light's shadow up through the matrix it was drawn with (`local_shadow_visibility` in `common.wgsl`),
  so it falls in the deferred pass, on glass and in the editor viewport alike; off-screen casters inside a light's layers
  are kept for them. Only the sun and one point light could cast before. The editor's light sections have a checkbox for
  it (and the point light's the range row it lacked), and the `lighting` and `spotlight` demos' lamps cast (the latter's
  documentation said its sixteen cones did).
  Desktop only, as every shadow is.

- **A game's own surface, drawn deferred.** `Renderer::add_surface_material(label, wgsl)` composes a game's
  `fn material_surface(input: SurfaceInput) -> Surface` into the engine's G-buffer and lit forward shaders, in place of the
  engine's material, and `MaterialType::CustomSurface(id)` draws it: written to the G-buffer as `Pbr` is — so the deferred
  lighting, SSAO, SSR, SSGI, decals and the velocity target all see it — and lit by the forward shader in the browser, on a
  phone, in the editor viewport, transparent and as glass. `gizmo::surface` holds `Surface` and `SurfaceInput` (position, UV,
  vertex colour, the geometric frame, the instance's material values, the face, the pixel, the clock, the camera), and
  `gizmo::material::standard_surface` is what `Pbr` draws, to start from. A WGSL error is `SurfaceError::Compose`. Measured: a
  surface returning `standard_surface(input)` draws `Pbr`'s frame to the byte. A material of the game's own could only be a
  forward pipeline (`MaterialType::Custom`) until now. **Breaking, mildly:** `pipeline::LitLobes` is `LitSet`; the engine's
  material moved from `gizmo::surface` to `gizmo::material` (`evaluate_surface`, `surface_uv`, the group-1 bindings) for a
  shader that imported it.

- **A system's body changed while the game runs.** The default-off `hotpatching` feature (`gizmo-engine`, `gizmo-app`,
  `gizmo-core`) calls every system, run condition, `pipe` stage, observer, hook and `DynamicSystem` body through subsecond's jump
  table, and connects the app to the Dioxus CLI; `dx serve --hot-patch` then swaps a body without a restart. Verified with
  `demo/src/bin/hot_systems.rs` and `dioxus-cli` 0.7.10: the patch took 1.7 s and the world kept its state. Debug builds, the
  game's own crate, bodies but not signatures — subsecond's limits, in `gizmo::core::hotpatch`. **Breaking, mildly:**
  `World::register_on_add`, `register_on_remove`, `register_on_set`, `register_on_replace` and `register_despawn_hook` take the
  closure (`impl FnMut(&mut World, Entity)`) instead of a `Box<dyn …>`, so the closure keeps the type a patch needs; a
  `Box::new(|w, e| …)` written out still compiles only where its parameters are annotated — drop the `Box::new`.

- **A query term can be written outside `gizmo-core`.** `WorldQuery` and `ReadOnlyQuery` were sealed; they are `unsafe trait`s
  now, as in Bevy, with the contract on them, `query::declare_access` for a term's `check_aliasing`, and `World::sparse_set(key)`
  for one that reads a sparse component. `tests/downstream_query.rs` writes Bevy's `Has<T>`. `FetchComponent` stays sealed: it is
  the shared half of `&T`, `&mut T` and `Option<..>`. **Breaking** for nothing outside the crate, which could not implement them.

- **Components defined while the program runs.** `World::register_component(ComponentDescriptor::new("Health", layout))` returns a
  `ComponentKey`; `insert_by_key` / `remove_by_key` put a value on an entity and take it off, through the same path
  `add_component` / `remove_component` take; `DynamicQuery::builder().read(a).write(b).without(c).changed(d)` iterates by key, types
  and runtime components mixed; `DynamicSystem` runs queries in a schedule with their access declared. Drop and clone glue, sparse
  storage and immutability are the descriptor's to choose, and hooks reach one through `World::component_hooks_mut(key)`.
  **Breaking:** `World::clone_entity` returns `Result<Vec<Entity>, CloneEntityError>` — it refuses an entity carrying a component
  that owns something and cannot be cloned, and says which; `ComponentInfo::of_type_id`, which made up a zero-sized info for a
  type it did not know, is gone, and `ComponentInfo` has a `mutable` field.

- **Latin lies on its side in a column.** `Text::in_columns` sets Han, kana and Hangul standing and everything else a quarter turn
  clockwise, as CSS's `text-orientation: mixed` does, on the screen and in the world. `.upright()` stands everything, which is what
  columns did until now. **Looks change** for Latin in a column.

- **`Schedule::set_executor(ExecutorKind::Sequential)` and `Stepping`.** A batch's systems one at a time in the order they were
  added, for a frame that must repeat exactly; and a resource that holds every schedule until told to go on, a frame or a system at
  a time, without losing a change made during the hold.

- **Plurals by CLDR's rules.** `Locale::format_count` and `LocalizedText::with_count` pick `zero`, `one`, `two`, `few`, `many` or
  `other` as the language asks: Russian's 1, 21 and 2, 22 and 5, 11, Arabic's six, Polish's three. A table need only write the
  forms it uses. The browser build grows by what the rules weigh; see the commit.

- **An app reads as a Bevy one does.** `App::add_systems(Startup, setup)`, `add_systems(Update, (a, b).chain())`,
  `add_systems(FixedUpdate, (c, d))`, `insert_resource`, `init_resource::<T>()`, `add_plugins((a, b))`, on both `App`s, with
  `Startup`, `Update` and `FixedUpdate` in the prelude. A tuple of systems may now hold configured ones (`a.after(..)`). The older
  names remain as the one-at-a-time form.

- **An image as the sky: `Renderer::set_environment_map`.** `EnvironmentMap::from_hdr` reads a Radiance `.hdr` panorama,
  `from_equirectangular` takes pixels, `with_intensity` and `with_rotation` shape it. It lights the scene, is reflected in it, and
  stands behind it, on the desktop path and in the studio viewport. It takes a slot of the reflection probes' array, so a scene
  has three probes beside one. Not on the web, as probes are not.

- **`FogMode`.** `Fog::squared()` closes in as the square of the thickness, `Fog::linear(color, start, end)` is a straight ramp.
- **`Renderer::bloom_softness` and `bloom_energy_conserving`.** How far below its threshold bloom starts, and whether the glow
  comes out of the light that made it rather than adding to it.
- **`TonemapCurve::ReinhardLuminance`.** Bright saturated light keeps its hue.

- **`query_data!`: a named query term.** `query_data! { pub mut struct Target -> TargetItem { pub health: &'static mut Health, .. } }`
  and then `Query<Target>`, `target.health`. What Bevy's `#[derive(QueryData)]` does; the item's name is written out because a
  declarative macro cannot make one. Without `mut` it is read-only, and a `&'static mut` term in it does not compile. Everything
  goes through the tuple of its fields, so the scheduler sees the same access.

- **`add_startup_system`, on both `App`s and `gizmo_core::system`.** A system that runs once before the first frame, with a `Query`
  and `Commands` and the rest, which a setup closure cannot be. After the initial state's `on_enter`, before the first fixed step.

- **`LodGroup::with_crossfade(metres)`.** A level change dissolves over a band around its far edge instead of popping: the two
  levels split the pixels between them by a screen-space pattern, so no pixel gets both or neither and nothing blends. After the
  last level, the entity fades out and then is gone. Both draw loops, lit and unlit.

- **`Material::with_clear_coat_roughness`.** From the hard lacquer that every coat has been (0.08) up to 1: worn paint, satin.
  Both paths, with no new render target. A coat was never near-binary, as the docs said: that was a highlight saturating the tone
  curve. Dim enough to read, 0.2 adds 72 and 0.8 adds 217.

- **Depth of field through a lens: `PostProcess::with_lens(focus, f_stops, max_blur)`.** A thin lens, with the focal length from
  the sensor (`dof_sensor_height`) and the camera's field of view, so a long lens is shallower, as is a wide aperture.
  `dof_max_depth` limits what a sky counts as. The focus band stays. **Looks change** for any camera with a blur: the radius is
  now in texels of the frame rather than fractions of a 1920×1080 one, 24 taps replace 8, a sharp thing no longer glows on
  the blurred background behind it, and a blurred foreground has a soft edge over what is in focus behind it.

- **`SsaoState::set_quality`.** 8, 16 (the default), 32 or 64 samples a pixel.

- **`DespawnOnEnter(S::X)`.** The other half of `DespawnOnExit`: the entity goes, with its children, when `X` is entered, ahead
  of `X`'s `on_enter` hooks. A loading screen, whichever state it was spawned in.

- **Wireframes per entity: `Wireframe`, `NoWireframe`, `WireframeColor`.** The marker draws one entity's lines with
  `WireframeConfig::global` off, the opt-out keeps one out with it on, and the colour is that entity's, over
  `WireframeConfig::color`. The studio viewport draws them too, and honours `global`, which it had not. A line in the lit colour no
  longer carries reflection-probe light: the pipeline's group 5 is the colour now.

- **Glass: `Material::with_transmission` and `with_thickness`.** A surface lets light through instead of scattering it: tinted
  by its albedo, blurred by its roughness, bent by its index of refraction over its thickness, with the highlight and the
  reflection still on top. It works on both render paths and in the studio viewport. With glass in view the frame is drawn in
  two passes and copied between them, with a mip chain for the blur; without any, there is one pass, no copy and no texture.
  `KHR_materials_transmission` and `KHR_materials_volume` reach it, without their textures. It is screen-space: only what is
  on screen shows through, one pane does not show through another (the nearest wins), and blended surfaces and particles
  behind glass are not seen through it. The attenuation colour over distance is not there; albedo is the tint.

- **`Material::reflectance` and `with_ior`.** How much a non-metal mirrors head on: 0.04 unless a material says otherwise,
  `with_ior(1.33)` for water, `with_ior(2.42)` for diamond, `with_ior(1.0)` for no highlight at all. It moves the highlight
  and the environment reflection on both render paths, and the Fresnel of screen-space reflections, which read a literal
  0.04. A glTF file's `KHR_materials_ior` and `KHR_materials_specular` reach it; the specular colour contributes its
  luminance and its hue is lost, and the extension's textures are not read. No new render target: the magnitude of the
  channel that held `receives_shadows`, whose sign now holds it. A material that sets nothing draws as before.

- **Sprites have mipmaps and can be packed.** A `SpriteFilter::Linear` image has mipmaps, so a large image drawn small
  stops aliasing, built weighted by alpha and in linear light so a soft edge does not go dark and a checker keeps its
  brightness. `Renderer::load_sprite_atlas` packs a set into one texture with edges repeated into a margin, and sprites of
  it share a draw call however they are ordered: red, blue, red cost 3 apart and 1 packed. **Looks change:** a `Linear`
  sprite shrunk below its size is now smoother, and a `Linear` sheet shrunk far below its size can bleed between cells;
  `Nearest` has no mipmaps.

- **`a.pipe(b)` hands a value over.** What `a` returns arrives as `b`'s first parameter, `In<T>`; a pipe is one system to
  the scheduler, with the union of what its halves touch, each half keeping its own `Local`s, and it can be piped again.
  **Breaks:** what was called `pipe`, which handed nothing over, is now `then`.

- **Custom relationships.** `relationship!(struct Likes -> LikedBy;)` and `World::register_relationship::<Likes>()`: the
  reverse index stays right through insert, overwrite, remove, despawn and clone. `register_relationship_with` and
  `OnTargetDespawn::Despawn` make a target take its sources with it.

- **Immutable components.** `impl_component!(T; immutable)`, and `&mut T` in a query does not compile.

- **A system parameter can be written outside `gizmo-core`.** `SystemParam` was sealed; it is `unsafe trait SystemParam` now, as
  in Bevy, with the contract on the trait: `get_access_info` declares everything `fetch` touches. **Breaking** for nobody outside
  the crate, since nobody could implement it; `system_param!` still needs no `unsafe`.

### Changed

- **Android: a game fills the screen — the system bars, a tablet's taskbar among them, are hidden.** `WindowMode` did
  nothing there (winit's fullscreen is a no-op on Android), so the taskbar covered the bottom of every game on the
  tablet. Now `Fullscreen` hides the status and navigation bars (a swipe from the edge shows them for a moment),
  `Windowed` shows them, the app starts with `Fullscreen` inserted, and the mode is applied again when the app
  gets focus back (Android brings the bars back after a dialog or the recent-apps screen). The bars are views only
  the UI thread may touch, so the engine hands the activity a `Runnable` for `runOnUiThread`: one small Java class,
  `crates/gizmo-app/android/SystemBars.java` (`WindowInsetsController` on API 30+, `setSystemUiVisibility` below),
  committed as 1.6 kB of dex and loaded from memory (`InMemoryDexClassLoader`, API 26 — the apps' minimum);
  `scripts/android-dex.sh` rebuilds it. A failure is logged and the game runs on with the bars.

- **Cloth and soft bodies are four times faster, with the same results bit for bit.** Measured in `sinama`: two
  24×24 cloths under ten balls 12.5 → 3.4 ms a frame, twelve stacked jellies 12.6 → 3.8 ms. Three costs, none of them
  the physics: the cloth's edge pass bounded each collider by a sphere round its centre — 17 m for the 24 m floor box
  under the cloths, so every edge was tested eight times against the floor every sub-step (12 of the 12.5 ms); it
  and the node pass now skip a collider whose own box, grown by the reach, is clear of the node or edge. The soft
  contacts found every body's surface — a hash map of every face — every sub-step, 36 times a frame; the surface is
  topology and does not change within a frame, so the ECS step finds it once (`soft_contact::resolve_soft_contacts_with`).
  And a soft body's element forces went through the thread pool for 48 elements, where the hand-off cost more than
  the work; under 512 elements they are summed in place, in the same order. `jole --test` 3.0 → 0.7 s. Tests:
  `a_collider_out_of_reach_is_never_narrow_tested` (68 580 narrow tests against the floor without the skip, 0 with),
  `surfaces_found_once_a_frame_resolve_as_found_every_sub_step`.

- **A camera looks where its transform points.** Its aim was the `yaw`/`pitch` on its `Camera`, and
  `Transform::rotation` was ignored — so four games (`arazi`, `jole`, `kayik`, `topcu`) that turned their cameras by
  the rotation never turned them, and the tree wrote that ignored rotation in three conventions of its own, none the
  camera's (the simple scene's fly camera wrote the mirror image of its aim). Now the aim is the entity's world
  rotation — `GlobalTransform`, else `Transform`; unrotated looks down −Z with +Y up — so a camera on a car's child
  turns with the car, and a weapon parented to an FPS camera turns with the view. `Camera::view(position, rotation)`,
  `Camera::front`/`right`, `Camera::rotation_from(yaw, pitch)` for a controller that thinks in angles (its front is
  `forward_from`, so a view is the view the fields gave, to 1e-5), `Camera::yaw_pitch_of` back, and
  `Camera::looking_at(position, target)`. `FpsLook`, the studio's editor camera, the simple fly camera, `CameraBundle`
  (its `yaw`/`pitch` become the rotation), the pointer's ray, the audio listener (now through the camera's parents
  too) and the shake all read and write the rotation. The studio's orbit placed the camera off its pivot (it built
  `R_y(yaw)·R_x(pitch)·Z`, not the aim); it orbits the pivot now. Scenes are **version 2**: loading a version-1 scene
  turns each camera's `yaw`/`pitch` into its rotation (through its parent's, for one under a turned parent), and
  prefab loading now migrates too — it did not at all. **Breaks:** `Camera::{yaw, pitch}` are gone,
  `Camera::new(fov, near, far, primary)`, `get_view`/`get_front`/`get_right`/`sanitize_angles` are gone,
  `screen_to_ray`/`world_to_screen` take the rotation, `shake_view(world, id, position, rotation) -> (Vec3, Quat)`.
  Tests: `rotation_from_aims_like_the_angles_and_reads_back`, `looking_at_aims_at_the_target`,
  `an_old_camera_s_yaw_and_pitch_become_its_rotation`, `the_scene_migration_aims_a_camera_as_the_renderer_does`.

- **`VehicleController::steering_input`: positive now steers right.** It steered left, while everything that feeds it
  — `move_axis`, a stick, the D key — is positive to the right, so every game had to negate it, and two (`arazi`,
  `dunya`) did not and drove A/D backwards. Now input passes through: `pist`, `car_demo`, `vehicle_scene`, `arazi` and
  `dunya` lost their negations, the AIs flipped their sign. `Wheel::steering_angle` stays a yaw about +Y (positive
  left). **Breaks:** a game that negated its input now steers the wrong way — drop the minus. Test:
  `a_four_wheeled_car_drives_forward_and_steers_right` (both signs).

- **The forward-only path's lit shaders carry only the kinds of local light a scene has** (`pipeline::LightShape`:
  `LOCAL_LIGHTS`, `SIZED_LIGHTS`, `RECT_LIGHTS`, built in by `SceneState::set_forward_lights` as the probes and the
  shadows are). The local lights' loop and its cluster lookup ran in every lit fragment whether or not a scene had a
  light, and a light's loop held the rectangle's, tube's and sphere's lighting whatever kind it was: on an Adreno 618
  a branch not taken is not free. Measured there (Nişancı, portrait, 20 readings a build, in turn): under one plain
  point light added for the measurement, 56 and 53 fps before, **92** now; Nişancı as it is, with no local light,
  87 and 74 before, **127** now. Taken apart first — the same light with only the plain lighting in the loop read
  92.5 against 64, and with almost nothing in it 120. The desktop's shader has every kind, as before.
- **A single cascade reaches only as deep as the camera sees into the scene** (`ShadowSettings::fit_to_scene`, on where
  one cascade is drawn — the forward-only path, a browser's and a phone's). That cascade holds the whole range, so its
  texels followed the 40 m whatever the scene: `pinbol`'s table, 4.2 m deep from its camera, was shadowed in 31.5 mm
  texels (a phone held upright, 60° of view). The walk keeps the box around what it drew (`Renderer::scene_extent`,
  `csm::SceneExtent`, not the sky, a backdrop or the grid — `SceneExtent::takes`, both draw paths), the next frame's view
  is cut against it (`csm::seen_depth`: the deepest corner of frustum and box, the frustum read out of the view's own
  matrix), and the reach is that depth past the fade band, rounded up to a half octave (`csm::fitted_reach`) so the
  texel size changes only at those steps: 5.66 m and 4.5 mm for the table, whose bumpers' shadows, faint smudges over
  40 m, are whole on an Adreno 618. It costs that phone about 0.3 ms: 108.8 fps against 112.0 and 112.8 without it
  (in turn, 10 readings each of SurfaceFlinger's last 127 presents). Not in drawing the map — the table covers about
  3.5 % of it now and 0.07 % before, 146 000 texels of depth — and not taken apart further.
  A floor to the horizon seen from above ends where the view's top edge meets it. Off on the desktop, whose four cascades already put fine texels near the camera
  and whose volumetric light reads them in the air past the last surface; `with_fit_to_scene(true)` turns it on there.
  `compute_directional_cascades_with` takes the seen depth, `SceneSetupInputs` the box. `pinbol`'s sun turned too: it
  fell along the camera's view, so every shadow lay behind its caster, inside what the caster hid from the camera.
- **`receiver_axes` in `common.wgsl` returns a `ReceiverAxes` (two `vec3`s, `u` and `v`) where it returned a `mat2x3`**,
  and the shadow lookups take it. The forward-only path takes no matrix that is not square, after one crashed an Adreno
  618's compiler, and its sun shadow will read these; on the desktop every frame is as it was.
- **The forward-only path's environment cube is drawn in one pass.** Every face of every mip is a tile of one atlas
  (768 × 240 texels, 1.5 MB), drawn together and copied into the cube a tile at a time, where it was a pass for each face
  of each mip, 24 of them. On an Adreno 618 a sky that changes every frame — Nişancı under Sunset Gold with its sun turned
  every frame — ran at 67.4 fps and runs at 137.9 (40 readings each; about 156 standing still): the redraw costs 0.85 ms
  where it cost 8.4, which was the passes, not the texels.
- **An `IrradianceVolume` bakes the light the scene bounces, captured from each probe** — where it baked each light's
  direct light analytically, which the lighting pass then added again on top of the light's own, unshadowed. From each
  probe the lit scene is drawn six ways, as a reflection probe's faces are, with the sky left out (the background black,
  no environment map, skybox or backdrop: `Renderer::skip_sky`, set by the capture), and each face is box-filtered to 32²
  and projected into the probe's harmonics on the GPU (`irradiance_bake.wgsl`). The floor before a sunlit red wall turns
  red with the volume (mean red − blue −1.95 → 13.21) and a probe 0.4 m from the wall reads the wall's own 0.74 red
  towards it; a floor under a lamp alone is left as it was (155.61 → 157.00). A volume bakes on its first frame, when it
  changes and on `IrradianceVolume::request_capture()` — not when a light moves; a 4×3×4 volume is 288 renders. A
  volume removed takes its bake with it. `capture_irradiance_volume` runs in `draw_ahead_of_views`, before the
  reflection probes, in place of `sync_irradiance_volume`, which is gone; `IrradianceState` has `begin_bake`,
  `record_bake_face`, `record_bake_probe`, `record_bake_finish` and `read_probes`. **Breaking:** `ProbeGrid::bake_from_lights`,
  `gi::BakeLight` and `gi::Emits` are removed. **The coefficients hold irradiance over π** (`gi::COSINE_BANDS`):
  `SHCoeffs::add_directional_light` projects a light as a matte surface takes it — it read `9/4π` of a light's
  irradiance head-on where a matte surface takes `1/π` — and `SHCoeffs::add_ambient` and `IrradianceVolume::ambient`
  are a radiance, read back as it is (an ambient of 1 read `1/4π`). `SHCoeffs::from_gpu_data` reads the layout back.
- **The sun's cascades draw a solid by its front faces** — what the sun meets — where they drew its back faces, so a
  soft shadow measures its penumbra from the side the light meets: a 1.2 m cube and a 5 cm slab with the same top cast
  the same soft edge (by back faces the cube's was half as wide), a 3 m pillar's penumbra reads 18 / 103 / 236 pixels at
  0 / 0.02 / 0.06 rad (18 / 91 / 196), and the cascades hold a 3 cm step's whole shadow (660 dark pixels against 363).
  The lookup's biases and the receiver's plane keep a lit face off its own depth: with the sun 17°–72° off overhead,
  sharp or soft, no floor shadows itself by 2 levels of 255 — a slab on every lit path, a plane, a normal-mapped plane —
  and no cube does.
  `SceneState::shadow_pipeline_for(front_faces, cuts)` and `SurfaceMaterial::shadow_pipeline(front_faces)` take the
  closed-mesh choice by its new name. A local light's layers still draw every caster by both faces.
- **A frame with no sun draws no cascades.** Every lookup of the sun's cascades asks for the sun first, and a sunless
  frame drew all four anyway, every caster in each, and kept objects off screen for them. `SceneSetup::draws_cascades`
  and `SceneSetup::shadow_view_projs` decide it for both paths, and `SceneSetupInputs::shadow_maps` (was
  `local_shadows`) says whether a path draws shadow maps at all: the forward-only path — a browser, a phone — kept
  off-screen objects for the sun's cascades it never draws. `ShadowCaster` and `SceneSetupInputs::shadow_caster` are
  gone: the editor fitted the cascades to its first light when there was no sun, and nothing ever read them — a light
  that should cast says so with `casts_shadows`, in the viewport as in the game.
- **`Renderer::point_shadows_enabled` is gone**, with `ShadowFrame::{point_caster, point_shadows_enabled}` and
  `SceneSetupInputs::point_shadows_enabled` (now `local_shadows`, whether a path draws the local shadow layers): a light
  says for itself whether it casts (`casts_shadows`). `SceneUniforms` carries the local shadow layers and each light's entry
  in them (3 216 bytes fixed and 68 a light, 20 624 in all; the uniform floor now caps the light array at 916), and
  `cascade_params.w` is unused. The shadow group's binding 2 is the local shadow array (`texture_depth_2d_array`), not a
  cube. `SceneState::{point_shadow_*}` became `local_shadow_maps`, `local_shadow_uniform_buffers` and
  `local_shadow_pass_bind_groups`, with `ensure_local_shadow_layers`.

### Fixed

- **A visible object's data is copied once less, and its last-frame model only when something reads it.** The
  collection dealt each object's instance, last-frame model and box into per-region arrays and then copied them on into
  the instance array; it now deals them straight into the final layout (region A, then region B), kept between frames.
  And an instance's last-frame model — looked up in the motion history, carried through every copy and uploaded — is
  only of use to the G-buffer's velocity, which nothing reads without TAA, motion blur or SSR: without a reader none is
  looked up or uploaded, and `gbuffer.wgsl` takes the current model in its place (a flag in the motion uniform), so the
  velocity is the camera's motion alone — not the projection of a zero matrix. Static city, 11 685 draws: collection
  3.9–4.2 → 3.2 ms. `nothing_drawn_forward_writes_velocity_nothing_reads` covers a cube drawn through the G-buffer too.
- **The draw list is sorted by its keys, not by moving its items.** A `DrawItem` is some 200 bytes and a sort moves
  what it sorts O(n log n) times: sorting 11 685 of them was a sixth of the collection, most of it `memmove`. The
  (layer, depth, order, index) keys are sorted and the items then move once along the permutation's cycles
  (`permute_into_order`, tested against a gather on random permutations). About 0.9 ms a frame in paired runs of the
  static city measurement, which now also prints the collection and the forward recording on their own.
- **The draw's per-frame material and mesh passes read only what changed.** `rebind_changed_materials` cloned and
  compared every material's sources, and `describe_meshes` compared every mesh's source string, every frame — in
  `nfsu2-gizmo`'s 14 600-object city together 37 % of the draw's CPU time (MOTOR-NOTLARI #29). Both now read the
  components written since they last ran (`World::query_since`, a tick kept per world in `MaterialRebindTick` /
  `MeshDescribeTick`, as `sync_material_descriptions` has done since 2026-11-17) and the ones they have not seen.
  New tests `mesh_descriptions_follow_only_what_changed` (no GPU) and `material_rebinding_reads_only_what_changed`;
  both fail when the kept tick misses what is written after the pass in the tick it ran in.
- **The opaque world is drawn grouped by material.** The depth buffer decides what an opaque draw shows, so its
  order was left as the batches were built — ECS order, in a merged city a different texture every draw — and wgpu
  validates and tracks every bind group set on a pass. Opaque items now come ordered by what the passes bind for
  them (routing flags, registered material or surface, material bind group, skeleton, mesh buffer), by numbers
  taken when a batch is made in the order things were first seen, so the order is the same run to run and sorting
  costs no handle comparisons (sorting by wgpu's own handle order cost 3 ms a frame). Static city, 11 685 draws:
  `CommandEncoder::finish` 7.6 → 4.0 ms, the CPU side 15.2 → 12.3 ms. New test `opaque_draws_come_grouped_by_material`.
- **What nothing reads is not drawn: the forward surfaces' second pass.** Every surface drawn forward — unlit,
  baked-lit — was drawn a second time each frame, into the G-buffer's velocity (`record_forward_motion`), for TAA,
  the camera's motion blur and SSR. With none of them on it was drawn all the same, for a target nothing sampled:
  in a baked-lit city every draw was recorded and validated twice. The frame now asks whether anything reads the
  velocity and skips the pass when nothing does. The static city measurement (11 685 draws, TAA and SSR off as
  `nfsu2-gizmo` draws it): `CommandEncoder::finish` 13.0 → 7.6 ms, the whole CPU side 21.2 → 15.2 ms. New test
  `nothing_drawn_forward_writes_velocity_nothing_reads`; `what_is_drawn_forward_writes_how_it_moved` now turns a
  reader on (motion blur), as the motion it checks is written for one.
- **A camera with a wide depth range sees what is in front of it.** `Frustum::from_matrix` builds the far plane
  as `row3 − row2` of the view-projection, two rows equal to within `n / (f − n)`; `Plane::from_coefficients`
  took any normal shorter than `10⁻⁵` for degenerate and put `+Z, d = 0` in its place — a real plane through the
  origin. A 0.1 m near plane and a 20 km far plane give a far normal of `5·10⁻⁶`, so that frustum culled every
  object with `z < 0`: 14 611 of a static city's 14 620 objects, all in plain view. A degenerate plane is now
  `Plane::UNBOUNDED`, which culls nothing, and only a zero normal is degenerate; `from_matrix` builds each plane
  in `f64` and keeps it only when its normal is a thousand times longer than the `f32` rounding of the rows it
  came from — a far plane known to a few percent is tilted enough to cut into the frustum, and the GPU clips
  there anyway. `CameraBundle::fov` said degrees; it is radians.
- **A test that measures a static city's whole CPU frame** (`a_static_city_frame_full_cpu_cost`, ignored, release):
  the recording, `CommandEncoder::finish` and `Queue::submit`, with 68 textures that are really 68 bind groups.
  11 685 draws: recording 7.6 ms, `finish` 13.0 ms, `submit` 0.6 ms (AMD 780M).

- **A texture's mip levels show the texture.** `mipmap.wgsl` divided the pixel it was writing by the size of the level
  it was reading — twice the right size — so its coordinate stopped at 0.5 and each level was the top-left quarter of
  the one above, enlarged: level `n` showed the top-left `1/2ⁿ` of the image. Every texture whose mips the engine
  makes (the glTF loader, decoded and procedural textures, `Renderer::create_texture`) has been wrong past the
  distance where its first mip is chosen — the material paths since they got mip chains on 2026-08-06 (`004554d6`). On a repeating texture it reads
  as a coarser grain; on anything with a layout it is another picture: a road sign read "27 NORTH" at 8 m, carried a
  ghost of its own shield at 15 m, was nothing but the shield at 30 m and a grey corner from 60 m on, and a car's
  badges, lights and door lines did the same. Each level now samples the centre of its 2×2 block. The new GPU test
  checks every level of a 32×16 texture against the 2×2 means worked on the CPU, texel by texel; it fails on the
  old shader at the first texel of level 1.

- **Every translation track of a clip is applied.** A translation reached a joint only if its name contained `Hips`
  (a rule left from an early Mixamo integration): KayKit's lower-case `hips` lost its bob and its crouch on landing,
  and Quaternius' deer and sheep their body's sway. A clip that carries the character is `RootMotion`'s to take out.

- **The text pass built its queries a dozen times a label.** Every `Text` asked whether it was hidden, clipped, on
  which layer, a field, a dropdown, a translation, a typewriter, faded — each through a query of its own, and building
  a query walks every archetype; the UI boxes did the same per node. The lookups are built once a pass
  (`TextLookups`) now: `dunya`'s UI and text went from 6.8 ms a frame to 0.5. Laid-out text is also kept between
  frames, keyed by everything a layout depends on and checked on a hit.
- **A skeleton matched its clips to its joints every frame.** `evaluate_clip` searched joint names for every track
  (loosely, with an allocation per joint, when the exact name was missing) each frame for each character. The match
  is a `ClipBinding` now, made once per clip and skeleton and kept on the `Skeleton`; `evaluate_clip` is unchanged and
  `evaluate_bound` samples with a kept one. `dunya`'s 117 characters went from 5.1 ms to 3.0. Skin matrices upload
  the skeleton's own joints, not all 128 slots.
- **A view that draws no shadow maps no longer reads the last view's.** A view whose path draws no cascades still
  told the lighting its shadow range, so it sampled whatever the maps held — another camera's cascades, or nothing.
  It reports no range now, which the lighting reads as lit.
- **Character controllers no longer scale with the size of the world.** Two passes cast every grounded character's
  floor ray at every collider in the world, unbounded: `platform_carry` with no box test at all — each terrain tile
  walked cell by cell to its far side, for each of `dunya`'s hundred animals — and the step's own prefilter computing
  every collider's world box again for every character. The boxes are computed once a step now, the floor ray only
  meets colliders whose box holds it, and the controller's rays stop at their reach. `dunya`'s characters went from
  2.7 ms a step to 0.4, its whole frame from 5.2 ms to 2.8 (headless, driving).
- **A game's surface can let light through.** `SurfaceMaterial` built a glass pipeline, and the draw loops would have
  used it, but `Material::is_transmissive` answered `true` only for `MaterialType::Pbr`, so a surface with
  `transmission` was drawn as an ordinary one and nothing behind it ever showed.
- **A character climbs only what `step_height` allows.** The step probe was cast from `step_height` above the bottom
  sphere's *centre*, not the feet, and accepted a ledge up to twice that far below it, so a capsule of radius 0.35
  stepped onto anything up to ~0.65 m with the default 0.3 — in `dunya` the player walked over a bridge's railing and
  into the lake. It is cast from `step_height` above the feet now, and the field's docs say exactly that instead of
  "approximate". `dunya`'s bridge railings are solid too (only the deck was), and its self-test walks sideways into one.
- **The physics crates build without their `ecs` feature again.** `gizmo-physics-core`, `-rigid` and `-dynamics` all
  declare `ecs` as an optional default ("OFF drops `gizmo-core`"), and none of them built with it off: `HitEvent`
  (which reports entities), two `impl_component!` lines and a sync-only method used `gizmo_core` ungated. CI's
  powerset gate covers only `gizmo-app` and `gizmo-engine`, so nothing saw it; all three pass a depth-2 powerset now.
- **A mesh hung on a bone follows it.** A glTF node with a mesh that is not skinned but sits under a joint — a
  helmet on the head, a cape on the chest, a sword in a hand — was spawned under that joint's entity, which nothing
  poses (the skeleton is posed, not the bone entities), so it stayed where the bind pose left it while the body moved.
  The spawner now hangs it from the model's root with a `BoneAttachment` to that bone and its offset from it.
- **A bone attachment is drawn where its bone is this frame.** `BoneAttachmentSystem` runs after the animation, which is
  after the frame's transform propagation, so every attachment was drawn a frame behind its bone. The system now
  writes the world matrix of each attached entity and of everything under it.
- **A CCD body bounces.** An island holding a CCD body is solved on the split-impulse path (TGS-soft lets a
  1753 m/s bullet through a 0.59 m wall), and that path solved the speculative contacts CCD makes without
  restitution: the body arrived touching at almost no speed and the next step's real contact had nothing to bounce
  with — an elastic hit landed as a thud (a Newton's cradle with CCD on: 2.475 / 2.475 m/s instead of 0 / 4.95), a
  bullet died at any wall. Each speculative contact's closing speed is now kept from before the solve, and every
  one that meets within the step gets its normal speed set to `−e·v₀` — Box2D v3's restitution pass, with the change
  handed back and added **after** position integration (a CCD contact spans the whole sweep; reversed in the solve,
  a 1200 m/s bullet turned 4.7 m short of the wall), kept out of the warm start, and on a contact already touching
  only when the bounce clears the threshold (`golf`'s ball bounced at every terrain crease otherwise). It only
  separates, so it cannot tunnel: `prop_ccd_never_tunnels` passes 5000 cases, and the `headless_stress_test` hash
  is unchanged. `ccd_makes_a_bounce_a_thud` — the one test in the tree waiting for this — is un-ignored and green;
  new `ccd_bullet_bounces_off_a_wall`. Three tests had asserted the old behaviour and were made inelastic or
  rewritten to the bounce.
- `gamepad_virtual_device` now says why it cannot run when the virtual pad's event node is unreadable (a
  `/dev/uinput` ACL without the `input` group) and skips, instead of failing on "face button" with nothing pressed —
  a permission that read as a mapping bug.

- **A UI node inside a hidden panel is hidden** (`gizmo_ui::Node::visible`). A `Display::None` subtree is not laid
  out, so its boxes kept the window's top-left corner — and their labels still drew there: `dunya`'s closed
  inventory leaked its title into the corner of every frame. The layout pass now marks a node invisible when it or
  an ancestor is `Display::None`, and the draw (backgrounds, `Text` on the node, dropdown rows) and the hit tests
  (`Interaction`, `pointer_over_ui`) pass it over. `Node` gains a field (default `true`). Test:
  `a_hidden_panel_hides_its_children`.
- **`dunya` looks less washed out.** Its sky lit the scene as strongly as the sun, in blue: a shadow on the grass was
  the colour of the sunlit grass beside it (150,194,160 against 150,186,154) and everything drifted to a pale pastel.
  The sky's light is cut to a third by day (`Sky::with_intensity`; the visible sky is the camera's clear colour, and
  stays), the ground's bounce is the grass's colour instead of the sky's, the sun is 3.0 instead of 2.2; the terrain
  mesh is twice as fine (1.56 m) and its grass varies — lush and pale patches, dry streaks, bare earth.

- **A walking character is drawn between the physics steps too.** The interpolation history recorded only rigid
  bodies, so a `CharacterController` — the player on foot, `dunya`'s animals and villagers — was drawn holding and
  jumping at the step rate (60 Hz under a 144 Hz display) while a car beside it glided, and a camera following it
  juddered: "a burst of speed, a lunge forward". It records every character now. Test:
  `a_walking_character_is_drawn_evenly_at_144`.
- **`VehicleController::drive(axis)`: one axis drives, brakes and reverses** — W/S or a stick with an automatic
  box: against the way the car rolls it brakes, nearly still it engages reverse (or comes out of it) and goes.
  Games wrote it themselves and two (`dunya`, `arazi`) wrote only the braking half, so S stopped the car and it
  never backed up. Test: `one_axis_drives_brakes_and_reverses`.
- **`GpuParticle::life` is the particle's age**, as the shaders have always treated it — spawned at 0, dead at
  `max_life`. Its documentation said "seconds of life left, dead at or below zero", and a particle spawned by that
  reading was born dead: `dunya`'s rain, every drop, which is why no rain was seen.
- `dunya`: the rain and engine loops are a soft hiss and a low hum instead of a harsh 900 Hz noise and a buzzing saw,
  and quieter; **H** turns the weather.

- **A car pulls away properly.** Two drivetrain bookkeeping errors held every car back off the line, worst at
  low speed, and neither was the tyre model: the force put on the chassis was the tyre's at the slip from *before*
  the step's spin update, a one-step lag that — through the implicit spin stiffness — acted as `K·r²·dt/ref_vel` of
  extra inertia on every wheel (~30 kg·m² per free-rolling wheel at launch, a real one ~1, so the front wheels
  dragged ~1 kN each); and each driven wheel carried the whole engine's reflected inertia instead of its share.
  Now the chassis gets the force at the slip after the update — wheel and chassis agree on it, `I·Δω/dt = T − F·r` —
  and the reflected inertia is split over the driven wheels like the torque. `dunya`'s car, full throttle from rest:
  32 → 40 km/h at 3 s, 0–100 km/h ~7.5 → ~6.3 s, at the grip of its rear tyres. Test:
  `a_car_pulls_away_at_the_grip_it_has`.
- **A swimmer walks out of a lake, and never into its bed.** The character controller swam whenever its centre was
  in the water, and the swim step holds the centre at the surface: at a shore it could never climb out, and over a
  bottom higher than half its height under the surface it pushed the feet into the ground — in `dunya`, a player
  0.95 m inside the shore, stuck. Water under chest height over the ground (`WADE_DEPTH`, 0.7 of the height) is
  now waded in the land mode, which climbs out; since that is more than half the height, swimming only happens
  where the feet clear the bottom. Tests: `a_swimmer_walks_out_of_the_water_up_a_shore`, and `dunya --test`
  swims from the boat to the shore and checks it is on land and never under the ground (0.95 m under without it).
- **`dunya`'s camera no longer bobs.** It followed the body's height rigidly — the walk breaking at every 3 m
  terrain triangle, jumps, the car's suspension — and shook up and down as it went; the height is now followed
  apart from the rest and softer (~0.3 s), the follow frame-rate independent.

- **A body left in the open world no longer falls out of it.** `open_world_chunk_system` despawns what a chunk owns,
  and the ground is a chunk's — but a car the player left, or a crate that rolled to the edge, belongs to no chunk:
  when its chunk unloaded it fell, and went on falling (measured in `dunya`: a car parked at the start, 6.9 km below
  the world two minutes after the player walked off; found by its `--test`, which drove it later and fell with it).
  With the `physics` feature, a dynamic body over a chunk that is not loaded is held — made kinematic at rest and
  marked `ChunkFrozen`, kept at rest while it waits — and gets its body type back, awake, when its chunk loads.
  `ChunkFrozen` is saved with the body (its `RigidBody` is saved kinematic while it waits, and only this says what to
  give back) — `scene_fidelity` caught it unsaved.
  Tests: `a_body_over_an_unloaded_chunk_is_held_until_the_chunk_is_back`, and `dunya --test` checks the two cars
  never driven are still on the ground at the end (fails without the hold).

- **A scene with no sun held the sun's cascades all the same.** They are a texel a layer until a frame draws them
  (`SceneState::ensure_sun_shadow_maps`, beside the local layers' growth, on the game path and both of the editor's), where
  they were 3072² × 4 from the start: 144 MiB on the desktop for a scene lit by lamps alone.
- **A phone held 168 MiB of render targets it never drew.** The forward-only path — a browser's, a phone's — draws no
  shadow maps, no light cookie and no bloom, and allocated all of them at full size: the sun's cascades 3072² × 4 (144
  MiB), a local shadow layer 1024² (4 MiB), the cookie array 256² × 8 (2 MiB) and two bloom targets the frame's size (14
  MiB at a phone's 1431 × 643). There each is a texel now, and cookies are neither loaded nor uploaded. On every path
  CAS's input is the frame's size only while CAS runs (`CasState::ensure_input`, called by the post chain, which takes
  `&mut self` for it; it was full size from the start though CAS starts off, 3.5 MiB on that phone), and the debug lines'
  buffer grows with the lines by powers of two up to `MAX_GIZMO_VERTICES` (200 000) where it started there, 5.3 MiB;
  `GizmoRendererSystem::update` takes the device for it. Measured on an Adreno 618, the memory Nişancı takes from the
  system (`MemAvailable` before and after it starts, six runs each, builds in turn): 406 MB on average before, 236
  after. `a_renderer_holds_memory_for_what_it_draws` holds both paths to it.
- **Every game failed to start on an Adreno 618 phone.** Without shadow maps, `baked_lit.wgsl` built a zero `mat2x3` and
  passed it to a `sun_visibility` that returned 1 without reading it, and the driver's Vulkan compiler dereferenced a null
  pointer building the baked-lit pipeline (since `c3adce93`, 2026-11-11; found by resolving the crash's return address
  in the build's own library to the pipeline's label). The forward-only path compiles none of the sun's shadow now, not
  even a placeholder, and `no_web_shader_holds_a_matrix_that_is_not_square` holds every shader that path composes, at
  every lit tier, to the shape: it names baked-lit's `mat2x3` four times against the old source.
- **A sun the sky does not have drew the environment cube again.** The forward-only path's cube was keyed on every
  input the presets take, so a turning sun drew it every frame under Studio Neutral and Midnight Neon, which keep lights of
  their own, and under a set sky: Nişancı with its sun turning ran at 62.9 fps on an Adreno 618 against 156 standing still,
  and reads 146.9 now. `EnvInputs::of` keys it on what `scene_environment` reads (`env_cube::preset_uses_sun`);
  `the_presets_left_without_a_sun_draw_none` holds the shader to the key. A 256-texel cube was measured on the same phone
  and not taken: it holds the sun's disc on a mirror within 3 of the desktop where 128 holds it within 9, costs nothing
  while the sky stands still, and 2.7 ms a frame while it is drawn every frame (`docs/CAPABILITY_GAPS.md`).
- **A preset drew a sunset's sun at the zenith in a scene with no sun.** Sunset Gold and Classic Daylight place their
  disc and glow by the scene's sun, and without one they took the placeholder a missing sun's direction holds, straight
  down. Each places its own now (`preset_sun` in `common.wgsl`): Sunset Gold's eight degrees over the horizon, Classic
  Daylight's at fifty-three, as Studio Neutral and Midnight Neon always kept their own lights. A mirror floor seen from
  above reads 63.7 where the disc read 247, and 246.0 looking along it towards the preset's own sun; a sun in the scene
  still places the disc, even one that lights nothing. This changes the look of a scene under those two presets with
  no sun: a rough floor seen from above, 80.88 where it read 186.27 under Sunset Gold. `scene_environment` and
  `preset_environment` take the frame's `sun_direction` as uploaded, its presence flag in `w`, where they took a
  direction; SSR's sky fallback calls `scene_environment` instead of copying it.
- **A smoke let through all of the volumetric air behind it.** The march splits the air at the nearest thing that
  blends, and the GPU particles were not one: with no pane in the frame all of a lamp's air behind a wall of smoke was
  added over the smoke at full strength. The particles are drawn into the split's depth where they show at all
  (`fs_veil` in `particle_render.wgsl`, `GpuParticleSystem::record_veil`): 52.10 of the air in front of such a wall and
  86.64 behind it, where it was 138.74 in front; an opaque wall in its place leaves 49.65 in front.
- **An irradiance volume baked point lights and no others.** A spot or a rectangle light was not in the bake, so a room lit
  by them baked its ambient alone. `ProbeGrid::bake_from_lights` takes `gi::BakeLight`s — a point, a spot down its cone
  (the lit shaders' ramp), a panel from its lit face (dimmer off its axis) — where it took `(position, colour, intensity,
  radius)` tuples, and the scene's volume bakes every one of them, rebaking when one is added, moved or turned.
- **A fill or rim light lit nothing.** Only the scene's sun was read from the world, so a `DirectionalLight` with
  `LightRole::Generic` — "an ordinary directional light, fill or rim" — and every sun after the first lit nothing: the
  floor under one read what it reads unlit. Each is a directional light in the frame's light array now, without a shadow,
  in every cluster (`clustered::assign_lights` puts a light of infinite radius in all of them), and the volumetric light
  scatters it as it scatters the sun: a fill 63° up lights a floor to 198.08, as the sun does, and leaves the floor
  beside a cube lit where the sun shades it.
- **Half of what a light is could not be set in the editor.** The inspector had no row for a point light's source radius
  and tube length, a spot's source radius, or a directional light's role, angular radius and contact shadows: a soft
  shadow, an area light's size or a contact shadow could be authored in code and not in the editor. Each has a row now
  (the sun's angular radius in degrees), and `every_field_of_every_light_has_a_row` reads each light's fields from its own
  serialisation and requires a row for every one, so a field added later without one fails by name.
- **A rough surface on the web and on a phone took the wrong environment.** The forward-only path reads the presets
  from a cube (`env_cube`) whose mip for a roughness of 1 was 4 texels across, where the presets keep lobes about 20°
  wide: a matte floor lit by the environment alone read 88.76 against the desktop's 66.23, Sunset Gold's metal one 94.96
  against 135.95, and every roughness between was off by up to 40. The sky's cube stops at 16 texels (`sky_levels`) and
  the shader takes the roughness across the cube's own mips: within 3.1 of the desktop under every preset, matte and
  metal. The memory is what it was and the bake is 24 passes where it was 36; a map's cube still goes down to 4 as a
  probe's slot does.
- **A moving unlit or baked-lit object had no motion of its own for TAA and motion blur.** Both read the G-buffer's
  velocity, which a surface drawn forward does not write, so its pixels kept the motion of what stood behind: an unlit cube
  moved 30 cm read 0 where a deferred one reads −0.0764, TAA reprojected it as if it stood still and motion blur left it
  sharp. After the forward pass each opaque surface drawn forward is drawn again through the G-buffer's vertex stage
  into the velocity's `xy` alone, where the forward pass left the depth (`fs_motion`, `DeferredState::motion_pipelines`):
  −0.0764 unlit and baked-lit, and nothing from one behind a still wall. Not water, a mirror or a game's own pipeline.
- **A pane let through all of the volumetric air behind it.** A surface that blends writes neither the G-buffer nor
  depth, so the march ran on through it and its air was added over everything: a lamp a metre behind a pane 98 % opaque
  moved 3 926 242 of the frame against 2 381 984 through an opaque pane. The nearest surface that blends is drawn alone,
  depth only, ahead of them (`VolumetricState::veil_depth_view`, through the G-buffer's prepass), and the march splits
  the air there (`VolumetricState::behind_view`): the air behind is added ahead of what blends, which shows it as much as
  it lets through (2 345 837), the air in front over everything (3 720 388 against 3 729 351, the lamp in front). The
  point-light falloff test draws its volumetric light again: a transparent floor and an opaque one under a lamp read
  227.94 and 228.45 with it (229.55 before).
- **SSR, SSGI and the volumetric march reached through what was drawn forward.** All three describe the G-buffer's
  surface and are added after the forward pass, and an unlit or baked-lit surface, or a game's own pipeline, writes depth
  and no G-buffer: an opaque unlit panel in front of a polished red cube on a floor took 12 137 and 18 569 of the 96 591
  and 100 681 SSR and SSGI move on those pixels (the cube's reflection, the floor's and the cube's bounce light), and the volumetric march went on through an unlit wall to
  the floor and sky behind it (1 275.0 against 479.9 for the same wall drawn deferred). A pass after the forward one
  writes how much of the G-buffer's surface the frame's depth shows (`DeferredState::seen_view`, `seen.wgsl`), SSR and
  SSGI are added in proportion to it, and the march stops where the depth says: none over the panel, 480.0 both ways.
  `DeferredState::depth_view` keeps the frame's depth for the passes that read it. And SSR and SSGI are added between the
  opaque world and what blends over it — glass, transparent surfaces, particles, the fluid — which shows them as much as
  it lets through: a pane 98 % opaque took 5 853 and 14 895 of that reflection and bounce light and takes 24 and
  67. A reflection no longer shows what blends; glass refracts a frame that has them. The forward pass is split there
  only when SSR, SSGI or glass needs it.
- **Contact shadows missed everything under about 2 cm.** The march read the f16 G-buffer, started a centimetre off the
  surface, wanted a 5 mm gap and stepped a sixteenth of its length at a time — a coin, which
  `DirectionalLight::contact_shadow_length` promised, cast nothing, nor did a 1 cm step. It reads the frame's depth now (the
  G-buffer group's binding 7), pixel by pixel: compared where it enters each pixel and where it leaves it, with the
  receiver's own depth run across a pixel as its tolerance. Under a 15° sun at about 1.1 cm a pixel, a 2 mm step darkens
  112 pixels, a 5 mm step 224 and a 1 cm step 336 (0, 0 and 0 before); a 3 cm step's 11.2 cm shadow 1 122 of its ~1 150
  (332 before, and the cascades hold 660 at their own bias). Open ground, flat or tilted 20°, seen steeply or grazing
  from three sides, changes by not one byte; at 1080p the march costs what it did. `DeferredState::new` and
  `DeferredState::resize` take the frame's depth view.
- **A lamp lit the air behind a wall, and a spot the air all round it.** The volumetric march gave every local light a
  bulb's sphere of glow and asked no light's shadow: a casting lamp behind a wall lit the air in front of it as if the wall
  were not there, a spot lit the air beside and behind its cone, and its cookie was no part of its shaft. Each light reaches
  the air now as it reaches a surface there — inside a spot's cone and through its cookie, and past its shadow when it
  `casts_shadows`. Measured on the march's own target: the air in front of a 10 cm wall with a casting lamp a metre behind
  it, 703.9 without the shadow and 1.18 with it (769.3 either way before); beside a 0.15 rad spot's cone, 0 (211 either
  side, against 260 in it). The march's samples were each stepped
  before they were taken, so the last landed up to a step past the surface its ray ends on — through a thin wall, into the
  light behind it; they end short of it now. The spot's cone is one function in `common.wgsl` (`spot_cone`), where the
  deferred and forward passes had a copy each. `VolumetricState::volumetric_texture` is `COPY_SRC`, so the scattering term
  can be read back on its own, and `VolumetricState::{width, height}` say they are the frame's size, which they always were.
- **A soft sun cast a sharp shadow on glass, in the editor and on every baked-lit surface.** The forward and baked-lit
  shaders filtered the sun's shadow 3×3 whatever `DirectionalLight::angular_radius` said. Every lit path takes one lookup
  now (`sun_shadow_visibility`, in `common.wgsl`): a cube's penumbra under a 0.05 rad sun is 406 pixels deferred, 415
  forward and 568 baked-lit (164 / 179 / 222 with no size), and 925 in the editor's viewport against 371. With it, the
  forward shader's shadows fade out over the end of the covered range (they ended in a line), and take
  `ShadowSettings::normal_offset`; the baked-lit one gives up its flat 16 cm depth bias for the shared slope-scaled one;
  the volumetric pass takes `ShadowSettings::depth_bias`; and the shadow fade is one function, where the deferred and
  baked-lit shaders each had a copy.
- **Two views in one encoder drew the first with the second's instances.** `SceneView` gave a view its own uniforms,
  clusters and shadow matrices, and left the instance buffer shared — and what a camera draws is what it sees. The guard
  test passed while its two cameras laid their instances out alike. Each view has its own instance buffer now
  (`SceneState::view_instance_buffer`, `view_instance_bind_group`, `view_instance_capacity`), and the guard's cameras see
  different objects.
- **A point light was half as bright on a forward-drawn surface.** The forward shader divided its falloff by `d² + 1`
  and the deferred pass by `d² + 0.01`, so a light a metre from a transparent surface — and from anything in the editor
  viewport, a browser or a phone — gave about half: a matte floor read 195.5 where the G-buffer's read 228.5. Both passes
  call `light_falloff` in `common.wgsl` now (the deferred pass's formula, which a rectangle light's integral agrees with).
- **A game with no background of its own was dark on the desktop and sky blue on a phone.** `Camera::clear_color`'s
  `None` meant each path's own: the deferred path's dark grey, the forward-only path's light blue. It is
  `frame_uniforms::DEFAULT_BACKGROUND`, the grey, on every path now. **Changes the look** of a browser or phone game
  that set no background, to the desktop's; set `Camera::clear_color` for another.
- **An opaque draw was blended where it was drawn forward.** The forward lit pipelines on the desktop, the forward-only
  path's `DETAILS` and `LOBES` tiers, the opaque unlit pipelines and a game surface's opaque set blended a texel by its
  alpha while writing its depth, so a cut-out's kept texels under 1 and an opaque material's texture alpha showed what was
  drawn first — the editor's frame changed between identical renders, by up to 1 577 pixels. None of them blends now
  (`pipelines::OPAQUE`), as the G-buffer never did; a transparent unlit draw takes `SceneState::unlit_blended_pipeline`,
  and `SceneState::unlit_for` takes whether the draw is transparent. **Changes the look** of cut-out edges in the editor
  and on the forward-only path, to the game's.
- **A cut-out cast its whole quad's shadow.** The shadow pass had no fragment stage. `shadow.wgsl`'s cut-out stage now
  asks the material where it is, for the engine's cut-outs and LOD crossfades and for every game surface (with its own
  `material_surface`, handed the frame's camera and clock through `ShadowVsUniform`). A cut-out cut away everywhere casts
  nothing, where it cast the plane's 184 pixels. Every shadow pipeline binds the same four groups — light, material,
  skeleton, instances — and `SceneState::shadow_pipeline_for` takes whether the draw cuts.
- **A point light cast an indexed mesh as its deduplicated corners.** Its six faces were drawn with `draw(0..vertex_count)`
  and no index buffer, so every engine primitive and import cast the wrong triangles — a plane only its first. They are
  drawn through the index buffer now: the same triangles indexed and flat cast the same 431 pixels.
- **A shadow-only object was drawn whenever it was drawn forward.** `ShadowCasting::Only` casts and is not drawn, and
  only the G-buffer passes asked: a blended, unlit, baked-lit or game-material `Only` object stood in the picture, and on the
  forward-only path (browser, phone), where every draw is forward, every one did — a transparent cube 5 658 pixels of it. The
  forward pass skips it now, and so does every draw loop of the editor viewport; its double-sided, transparent, glass, sky,
  backdrop and grid loops drew it too.
- **A plane cast no shadow.** The shadow pass drew every mesh by its back faces, which keeps a solid from shadowing
  itself and leaves a plane, a card or a sheet of cloth facing the light with nothing to cast: 0 shadow pixels against a
  cube's 236, single- or double-sided, from the sun and from a point light. `Mesh::closed` says whether a mesh closes over
  a volume (from its own triangles), and one that does not is drawn into the shadow maps by both faces
  (`SceneState::shadow_open_pipeline`, `shadow_pipeline_for`), in the game and in the editor. The plane casts 185, and does
  not shadow its own lit face.
- **The capsule mesh did not close.** Its equator ring was placed at 0 for both hemispheres, so each hemisphere's last band
  slanted into the middle of the tube and the tube's rims met nothing; an odd latitude count left no equator ring. Each
  band now moves with its hemisphere, and the count is rounded up to even.
- **The editor viewport drew a game's own pipeline with the engine's lit shader.** Its draw loops never read
  `Routing::custom`, so a `MaterialType::Custom` material showed in `gizmo-studio` as the engine's material with the lights
  skipped. Both kinds of game material are drawn from the renderer's registry there now, and an unregistered id draws nothing,
  as on the game path.
- **A hot reload never reached the deferred path.** `rebuild_pipelines` (`Renderer::rebuild_shaders`) rebuilt every pipeline
  but the G-buffer, prepass, environment-sky and lighting ones, so a reloaded `gbuffer.wgsl` or `deferred_lighting.wgsl`
  changed nothing in a running studio. `DeferredState::rebuild_pipelines` does it, and registered surfaces are rebuilt after.
- **A material's params buffer smaller than a `MaterialParams` failed far from its cause**, at a wireframe or debug-view draw
  that reads the group with the engine's shaders. `AssetManager::material().build` says so instead.
- **A reflection probe cost a phone 29 % of its frame rate.** The forward-only lit shader asked the probe uniform on every pixel
  which kinds of probe the scene had, and worked out the sky that a background probe then replaced. Which kinds there are is the
  same for a whole frame, so the pipelines are now built for it (`ProbeShape`: `PROBE_BACKGROUND`, `PROBE_BOXES`), and a scene with
  a background probe never samples the sky. Nişancı with a mirror floor on an Adreno 618, upright, one sitting: no probe 106.4 fps,
  a probe before 75.3, after 106.2; the reflection is unchanged. The desktop decides per pixel as before.

- **Inserting over a table component counted as adding it.** An overwrite fires `on_set` and `on_replace` and never `on_add`, but a
  table column stamped both ticks, so `Added<T>` reported the entity again — a sparse component's overwrite did not, so a re-insert
  was an add or not depending on where the component lived. Only `changed` is stamped now, in both.

- **`Changed<Children>` missed a second child, and a dead entity's handle read its successor.** `World::get_component_mut_ptr`
  stamped no change tick, so a write through it (the hierarchy, relationships, the inspector, scenes) was invisible to `Changed<T>`;
  asking for it now counts as a write, as `Mut<T>` does. And neither raw pointer checked the entity's generation, so a handle kept
  past a despawn read, or wrote, whatever entity reused the id. Both found while planning dynamic components.

- **A phone lost 13 % of its frame rate to features nothing in the game used.** The lit shader has three tiers on the forward-only
  path now: plain, `DETAILS` (back faces, cut-outs, crossfades, a material's own reflectance, blend modes, debug views) and `LOBES`.
  Batching picks one per draw (`routing::needs_details`, `SceneState::lit_pipeline`), `unlit.wgsl` splits the same way with `KEEPS`,
  and the desktop path has everything always. On an Adreno 618 in Nişancı, the phone upright and a floor filling the screen: 63.7 fps
  before the features, 53.6 after them, 63.1 now; on its side, 102, 89 and 103. A floor that takes `DETAILS` reads 84 where the plain
  tier read about 97. **Looks change** on the browser and on a phone: an opaque material's texel alpha is drawn solid,
  as the G-buffer always has. A surface that shows through says so with `is_transparent` or `alpha_cutoff`.

- **A phone draws 1.75 times as many frames: the environment comes from a cube.** On the browser and on a phone the presets and
  `Renderer::sky` were worked out at every fragment, twice, and that was most of the frame. They are drawn into a cube now, mip by
  roughness, when what they depend on changes (`env_cube`), and the lit shader samples it. Nişancı on an Adreno 618, upright: 52.9 fps
  before, 92.9 after, in one sitting; the floor's colour within 1 of 255. `scene_environment` in `common.wgsl` is the one function
  every path calls. The desktop path is unchanged.

- **The browser and a phone honour the tone curve, the exposure, the dither, the vignette and the grain.** Their composite applied
  fixed ACES and nothing else. `post_common.wgsl` holds the curves, the vignette and the dither for both composites; the reduced one
  takes the curve and which of the rest are on as pipeline constants (`post_process::sync_composite`). Bloom, depth of field, motion
  blur and chromatic aberration are still desktop only.

- **Colour look-up tables: `color_lut::ColorLut` and `Renderer::set_color_lut`.** A `.cube` file as a grade after the tone curve, or
  in its place fed `x / (1 + x)` or `log2` between two exposures: how Tony McMapface, SBDT and Blender's Filmic and AgX looks are
  made. On every path. `PostProcessUniforms::_bloom_pad` is `color_lut` now.

- **Glass absorbs over its thickness: `Material::with_attenuation(color, distance)`.** The light behind keeps
  `color ^ (thickness / distance)` a channel at a time, as glTF's `KHR_materials_volume` says, which the loader now reads.
  `Material::volume_transmittance` is the number. A glass instance carries it in its route flag, below -0.5.

- **A vignette of 0 is no vignette.** `PostProcess::vignette` said so, and the shader still took the corners to 73 %. **Looks change:**
  at the renderer's default 0.25 the corners are lighter, about 75 % where they were 52 %.

- **SMAA 1x: `Renderer::set_smaa(Some(SmaaQuality::High))`.** Edges, blending weights and neighbourhood blending, in FXAA's
  place in the chain, at the reference's four presets. Bevy's WGSL port of the reference, with its area and search tables under
  their MIT licence (`crates/gizmo-renderer/src/smaa/LICENSE`). Built the first time it is asked for.

- **A coloured specular: `Material::with_specular_tint`.** A non-metal's F0 a channel at a time, glTF's `specularColorFactor`, on
  both paths and in SSR. **Breaking for custom shaders:** `InstanceRaw` grew a `optics` vec4 (144 bytes), which also carries the
  glass volume that sat in the route flag; a custom shader declaring the instance struct must declare it, and
  `CustomMaterial::from_wgsl` panics with both sizes if it does not. The G-buffer's RT4 is `Rgba16Float` (48 bytes a sample).

- **Reflection probes on the browser and on a phone.** Group 0's bindings 6–8 carry them, and the lit pipelines are built with
  `PROBES` only while a scene has one (`SceneState::set_forward_reflections`). `reflection_probes.wgsl` takes its binding numbers as
  defs, and the irradiance grid's import has its own def, `IRRADIANCE`.

- **`Renderer::set_environment_map` works on the browser and on a phone.** The map goes through the reflection probes' prefilter
  into the cube those paths read their sky from, at its own resolution, and stands behind the scene. A `ReflectionProbe` is still
  desktop only, and those paths no longer capture one for nothing. `ReflectionProbeGpu::write_environment` takes a scale.

- **Fog is settled once a frame.** `frame_uniforms::frame_fog` picks the preset, the blend and the `FogMode`, and `height_fog` is
  arithmetic on every path. `SceneUniforms::fog` is always the fog in force, where its alpha used to be negative for "none set".

- **`Changed<T>` and `Added<T>` lost writes.** One tick per schedule run and a strict comparison meant a system saw nothing written
  after it in the same run, by a batch's commands after it, or between runs: a game's update hook, a physics step's hook. A query
  parameter now compares against the tick its own system last ran at, and the tick moves on between batches, so every system sees
  every write exactly once. **Behaviour changes:** a system that was missing changes now gets them. A marker spawned in the update
  hook now resolves (`AutoBoxCollider`, which documented the trap). The physics hash is unchanged. A query built from the world, in
  an `impl System` or a hook, still reads the world's window: it sees what came after the schedule's last run, and not what a later
  system of that run wrote.

- **The studio viewport ignored `Renderer::tonemap_curve`, its white point and `deband_dither`**, always drawing ACES.

- **A metal floor did not reflect the scene.** Screen-space reflections were added on top of the environment reflection and held down
  to a dielectric's Fresnel, so a polished metal showed the sky with a faint trace of what stood on it. What the ray finds now
  replaces the environment, weighted as the lighting pass weights it, in the metal's own colour: a red cube on a polished floor
  under a blue sky moves red up by 150 and blue down by 207 of 255. **Looks change** on anything shiny.

- **A cut-out's holes showed the sky on the deferred path, whatever stood behind them.** The depth prepass has no fragment stage,
  so it wrote depth over the holes, and the G-buffer pass then rejected what was behind them. A draw that discards has a prepass
  that discards. `Material::alpha_cutoff` also now works on that path at all: the G-buffer read only a glTF material's threshold,
  and a glTF `Mask` material now sets the field too. **Looks change:** foliage and fences show the world through them.

- **The back of a double-sided or transparent surface was lit with the front's normal**, on both render paths, so it read as turned
  away from a light shining straight on it (a pale panel: 195 from the front, far less from behind; 195 from both now). Found
  because SSAO's own fix let a test stop passing by accident: it had been seeing the inside of a cube as different only because AO
  had blackened it. **Looks change:** cloth, leaves and panes seen from behind are lit correctly.

- **SSAO darkened flat floors and marked the frame's edges.** A floor with nothing on it lost up to four levels over a quarter of
  a frame, and the frame had bands: dark along the top and left, where the blur read past the edge and got zero, and bright where
  samples fell off the screen and counted as unoccluded. All gone, and a flat floor is now untouched. **Looks change**: every
  scene with SSAO is a little brighter on open ground.

- **TAA let black into its neighbourhood along the frame's edge**, so what appeared there came in over many frames (186 against
  223, the frame after a white wall appears). The same read past the edge.

- **The studio viewport ignored `Renderer::sky` and `Renderer::fog`**, and its Game panel ignored the environment preset as
  well: both built their frame from defaults. A scene that set a sky by hand was lit one way in the game and another in the
  editor. **Looks change** in the Game panel of a project that sets any of these, to what the game draws.

- **Hooks reach every write.** `add_bundle` and `clone_entity` fired nothing and `spawn_batch` fired once in four, so an
  index kept by hooks was a guess. They take the per-component route for a type with hooks, and keep their fast path for
  one without.

### Added

- **Lines break where each script allows.** `Text::max_width` used to break only at spaces, so Chinese, Japanese and
  Thai, which have none, were cut between arbitrary characters, a full stop could start a line, and a Thai word was
  torn in half. `icu_segmenter` now gives the opportunities: UAX #14 for every script and the LSTM models Thai, Lao,
  Khmer and Burmese need. **Latin wraps differently too:** a line can now break after a hyphen.

- **Several sizes and faces in one text.** `Text::rich` still takes `("Can: ", WHITE)`, and now also
  `Span::new("5").color(RED).size(32.0).font(bold)`. Each line is as tall as the tallest thing on it, everything on a
  line shares a baseline, and wrapping measures each part at its own size. `FontLibrary::layout_styled` is the layout
  underneath. **Breaks:** `Text::spans` is `Vec<TextSpan>`, not `Vec<(u32, Vec4)>`.

- **Vertical text.** `Text::in_columns` sets a text top to bottom with the first column on the right, as Chinese,
  Japanese and Korean can be. `max_width` is then a column's length. Upright only: Latin is not turned on its side.

- **The line breaker costs the browser build 0.32 MB gzipped** (5.20 → 5.52 MB, +6.2 %; +0.40 MB raw). It carries the
  models for the scripts that write no spaces, and there is no way to choose a smaller set yet.

### Changed

- **`Query` has the shape of Bevy's.** `iter()` and `iter_mut()` yield the row's item and nothing else;
  whoever wants the entity asks for it in the query. All 625 call sites, 36 games and every demo moved in
  the same change, with no compatibility path.

  ```rust
  // before
  for (id, (mut t, v)) in q.iter_mut() { /* id: u32 */ }
  let q = world.query::<&Enemy>().unwrap();
  for (id, e) in q.iter() { /* ... */ }

  // after
  for (entity, mut t, v) in q.iter_mut() { /* with Query<(Entity, Mut<T>, &V)>, entity: Entity */ }
  let q = world.query::<(Entity, &Enemy)>().unwrap();
  for (entity, e) in q.iter() { /* ... */ }
  ```

  | Before | Now |
  |---|---|
  | `q.iter()` → `(u32, Item)` | `q.iter()` → `Item` |
  | `q.single()` → `Result<(u32, Item), _>` | `q.single()` → `Result<Item, _>` |
  | `par_for_each(\|(id, item)\| ..)` | `par_for_each(\|item\| ..)` |
  | `iter_chunks()` → `(&[Entity], Slice)` | `iter_chunks()` → `Slice`; put `Entity` in the query for the handles |
  | `iter_combinations()` → `((u32, Item), (u32, Item))` | `iter_combinations::<K>()` → `[Item; K]`; `for [a, b] in q.iter_combinations()` |
  | `for (a, b) in q.iter_combinations_mut()` | `while let Some([a, b]) = c.fetch_next()` |
  | `q.entities()` | `(Entity, ...)` in the query; `q.is_empty()` to ask whether there is anything |
  | `q.get_entity(e)`, `q.get_mut_entity(e)` | `q.get(e)`, `q.get_mut(e)` |

  `iter_combinations` now takes any `K`, not only pairs.

- **A filter is the query's second parameter.** `Query<&T, With<U>>` yields `&T`; the old
  `Query<(&T, With<U>)>` yielded `(&T, ())`, and every loop carried a `_` for it. A filter in the first place no
  longer compiles (`QueryData` and `QueryFilter` are the two sides). From a world, `query_filtered`,
  `query_filtered_mut` and `query_filtered_unchecked`. Entities without data: `Query<Entity, With<U>>` and
  `Query<(), With<U>>`.

  ```rust
  // before
  fn sys(q: Query<(Entity, &mut T, With<U>, Without<V>)>) { for (e, mut t, _, _) in q.iter_mut() {} }
  // after
  fn sys(mut q: Query<(Entity, &mut T), (With<U>, Without<V>)>) { for (e, mut t) in &mut q {} }
  ```

- **`for x in &q` and `for x in &mut q`** work, as they do on any Rust collection.

- **`World::query_entity` and `query_entity_mut` take an `Entity`** and check it, like `Query::get`. They were the
  last query entry points with a raw id, and answered for whoever held the slot.

- **A writable query term is `&mut T`, and there is one way to ask.** `Query<&mut T>`, `world.query_mut::<&mut T>()`,
  `Option<&mut T>`; the row's item is still [`Mut<T>`], which is what records the change. `Mut<T>` is no longer a
  query term.

  | Before | Now |
  |---|---|
  | `world.borrow::<T>()` | `world.query::<&T>()` |
  | `world.borrow_mut::<T>()` | `world.query_mut::<&mut T>()` |
  | `world.borrow_mut_unchecked::<T>()` | `world.query_unchecked::<&mut T>()` |
  | `Query<Mut<T>>`, `Query<(Mut<A>, &B)>` | `Query<&mut T>`, `Query<(&mut A, &B)>` |
  | `StorageView<T>`, `StorageViewMut<T>` | `Query<&T>`, `Query<&mut T>` |

- **`world.query::<Q>()` returns the query, not an `Option`.** Building one never failed: `Query::new` always
  said `Some`, so the type asked about 330 callers for an `.unwrap()` or `.expect()` and 130-odd for an
  `if let Some`, whose `else` branches could not run. Two of those logged a failure that did not exist. `query`, `query_mut`, `query_unchecked` and
  `query_cached` all changed. `SystemParamFetchError::QueryError`, documented as unreachable, is gone.

  ```rust
  // before
  if let Some(q) = world.query::<&Enemy>() { for e in q.iter() { /* .. */ } }
  let n = world.query::<&Enemy>().unwrap().iter().count();

  // after
  for e in world.query::<&Enemy>().iter() { /* .. */ }
  let n = world.query::<&Enemy>().iter().count();
  ```

- **`Query::get`, `get_mut` and `contains` take an `Entity` and nothing else,** so a lookup can no longer
  reach whoever got a dead entity's id. What held raw ids holds handles now, and code that passed `x.id()`
  around passes `x`:

  | Type or function | Was | Is |
  |---|---|---|
  | `HitEvent::{attacker, attacker_hitbox, victim, victim_hurtbox}` | `u32` | `Entity` |
  | `UiNavigation::{focused, focus}`, `Drag::{over, dropped_on}`, `DropTarget::{hovered_by, dropped}` | `Option<u32>` | `Option<Entity>` |
  | `HierarchyExt::{is_ancestor, descendants_inclusive}` | `u32` | `Entity` |
  | `active_camera`, `SceneData::{find_entity_by_name, entity_names, of_entities, save_prefab, load_prefab}`, `instantiate` | `u32` | `Entity` |
  | `collect_hidden` | `HashSet<u32>`, and a `hidden` parameter | `HashSet<Entity>`, no parameter: it asks the world |
  | `Action`/`Condition` behaviour-tree callbacks | `FnMut(u32, ..)` | `FnMut(Entity, ..)` |
  | `Query::live`, new `World::live` | `Option<u32>` | `Option<Entity>` |

  `World::reconstruct_entity` is gone. **Raw ids remain where they are the format, not a shortcut:**
  `BodyHandle` and the physics solver (its state hash keys on them), Lua numbers and `ScriptCommand`, scene
  files' `original_id`, renderer caches. `World::entity(u32)` is the one way across, and it no longer takes
  the allocator's lock: it reads the handle from the entity's row.

  `Entity` gained `Ord`. It sorts by generation first, so a sorted list of handles is not in id order.

  Measured against the previous commit, alternating the two: row iteration is within noise
  (`for_each_iter` +3 %). `get` by `Entity` pays for the generation check, over 50 000 entities in order:
  sparse 368 → 636 µs (7.4 → 12.7 ns a call), table 566 → 632 µs (11.3 → 12.6 ns), wide queries +1–3 %.
  The commit message of this change gives 26 ns for 10 000 table rows; that is wrong and this is the
  measurement.

### Fixed

- **A stale handle reached a new entity through `world.get_entity(x.id())`.** About 120 callers that went
  through the id now ask `world.live(x)`, which says `None` once `x` has died. `UiNavigation` loses its
  `focused_handle`, a second copy kept only to detect exactly this.

- **`iter_combinations_mut` could give two live `&mut` to one row, in safe code.** It was an `Iterator`, whose
  items outlive the call that made them, and row 0 is in the pairs `(0, 1)` and `(0, 2)` alike:
  `.collect::<Vec<_>>()` held both. `fetch_next` ties each combination to a borrow, so the previous one is
  gone before the next exists, and a `compile_fail` doctest holds that. It also removed the raw pointer and
  the `unsafe` block the old form needed.

- **Fluid was drawn over the whole frame, and through what stood in front of it.** `fluid_composite.wgsl`
  read the depth from the normal's channel, so no background pixel counted as empty, and it wrote no depth
  to test. It reads the right channel, writes `frag_depth`, and uses the real normal and view vector, so **the
  fluid looks different**. The demos that draw it open a window and were not looked at afterwards.

- **An unseen object that casts nothing was still built and uploaded.** `ShadowCasting::Off` kept an
  off-screen object from the shadow pass but not from the shadow-only instance list: a camera turned
  away from 19 882 such cubes still uploaded all of them. Now it uploads none.

- **The UI focus passed to a new widget on a dead one's id.** A menu rebuilt without calling `focus`
  again left the focus on whichever new widget took the id: highlighted, and Enter pressed it.
  `UiNavigation` now remembers the handle it saw and drops the focus when the id's entity is another
  one; a game focusing a widget it just spawned keeps it.
- **A fighter's new victim on a dead one's id was immune.** `FighterController::already_hit` is
  `Vec<Entity>` now, not `Vec<u32>`: a new entity on an id the move had already hit gets hit.

- **Every game in the browser was too dark.** The reduced path's composite left sRGB encoding to the
  surface, and a browser canvas has no sRGB format: on the web the surface is `bgra8unorm`, so the
  linear colour reached the screen as it was. `pinbol`'s table (`#1B4F72`) measured (1, 22, 63) in
  headless Chrome; it is (41, 89, 125) now, against (40, 89, 125) in the Android APK, whose surface
  is sRGB. The composite encodes when the surface will not (`ENCODE_SRGB`, a pipeline constant set
  from the surface's format).

- **A touch control made in answer to a touch never got that touch.** `VirtualStick` and
  `VirtualButton` claimed only a finger *landing* on them, and a control spawned on the first
  touch has no box until layout runs — by the next frame the finger is no longer landing. On a
  phone `nisanci`'s sticks appeared under the thumb and ignored it until it lifted and came down
  again. On its first frame with a box a control now also takes a finger already down inside it
  that nothing else holds (a stick centres where that finger is); after that frame only a landing
  finger counts, so one sliding onto a control that was already there still claims nothing, and a
  finger lifting over a brand-new button is not a tap. `nisanci --test` now lays a first finger on
  the left stick and checks the player moves (+0.00 before, +3.50 after).

- **Screen text ran off the side of a narrow window.** A pinned or screen-positioned `Text`
  wrapped only at `\n` or its own `max_width`, so a HUD line wider than the window lost its end
  past the edge — `pinbol`'s controls line on an upright phone (350 frame pixels across) lost its
  last third. It now wraps at the room the window leaves it, measured from its anchor point by how
  its box hangs off it: to the right edge for a top-left box, twice the nearer edge for a centred
  one, to the left edge for a right-anchored one; a narrower `max_width` still wins. Text placed
  by a host (a UI box, a tooltip) and world labels are unchanged.

- **The lit forward shader came out garbage on an Adreno phone.** On a Redmi Note 12 Pro
  (Adreno 618, driver V@0502, Chrome 156) `pinbol` drew speckles, rainbow noise on the bumpers,
  rails patched with other objects' colours and a quad of noise on an empty stretch of table —
  and flickered as it played. The desktop browser drew the same build clean. The cause was
  `gizmo_cluster_index(scene_: SceneUniforms, …)`: it took the whole scene uniform **by value**,
  17 040 bytes (nearly all of it the 256-light array), for five fields. That driver's compiler
  miscompiled the fragment shader around the copy: everything that depended on a fragment input
  (varyings, the instance id, even the fragment's own depth) was garbage in places, while a
  constant colour drew clean, and it did so with the light loop never running (the scene has no
  point lights). It now takes the five fields. Found by bisecting `fs_main` on the phone. Ruled
  out on the way, each by a build on the phone: the instance storage buffer (fed as vertex
  attributes instead), `firstInstance`, the depth format, depth precision, the HDR format's
  compression, blending, `@invariant`, skinning. A test fails any shader function in the forward,
  deferred or web schema that takes more than 1 KB by value (red on the old signature, 17 040 B).

- **The web build on a phone: the canvas, its size, the pointer, the console.** Found by running
  `pinbol` on a phone over `adb` (Android 13, Chrome 156):
  - the canvas was given the app's 1280 × 720 as its CSS size, over the page's 100 % — a phone
    392 px wide showed the canvas's top-left corner. In the browser no size is asked for now;
  - the `Resized` that reports the canvas's real size came while the renderer was still being
    built asynchronously, found none, and was dropped: the frame stayed at 640 × 360. The size is
    applied once the renderer is ready;
  - the web render cap was "640 wide or 360 tall": an upright phone would have got 192 × 360. It
    is a pixel budget now (640 × 360 of them, any shape): 350 × 657;
  - pointer and touch positions arrive in the canvas's pixels and the frame is rendered smaller,
    so every touch control and UI click landed off to the right or off the frame. They are scaled
    into the frame's pixels (exactly 1 on the desktop);
  - the console got every `tracing` event down to TRACE, each also put in the performance
    timeline — hundreds of lines a frame, 50 ms frames. INFO and up now, no timeline marks.
- **An absolutely positioned root UI node was never sized by its insets.** taffy lays a root out
  with no containing block, so `top: 0, bottom: 0` (or `left` and `right`) with an `Auto` size
  gave a box **0 px** on that axis — a touch button meant to cover half the screen covered none
  of it. Such a root now spans the window between its insets, as an absolute box inside a parent
  always did.
- **A new entity on a dead one's id was drawn with the dead one's motion.** `MotionHistory`
  (object motion for TAA and motion blur) keeps a slot per raw id; a new entity drawn on an id
  another was drawn on last frame got that one's matrix as its previous — one frame of motion
  vectors from the dead entity's place to its own, a streak or a ghost. The slot records the
  entity's generation now; a different one is a newcomer, with no motion.
- **A streamed texture could land on the wrong entity's material.** A finished decode names its
  waiting entities by raw id; a material despawned while its texture decoded had its id taken by
  a new entity, whose material got the old texture and kept it. The texture goes only to a
  material whose `texture_source` is still the path it asked for. `TextureReloadCompletion` has
  a `request_path` (the cache key is its canonical form, not always the same string).
- **A body on a dead body's id was told it had been in that body's contacts all along.** The
  contact cache is keyed by the pair's raw ids; despawn a body inside a trigger and spawn another
  there on the same id, and the new one got `Persisting` on every substep and never `Started` —
  an "on enter" never ran — and, in a solid contact, took the dead body's warm-start impulses.
  Removing a body now takes its cached contacts out, and the next step reports them `Ended`
  first, before its own events, so the order on the shared id is "left, then entered".
  `tests/joint_recycled_id.rs`.
- **A kinematic body driven once a frame moved in jerks (`FixedPhysics::advance`).** A
  `KinematicTarget` is reached "in the next step", so a frame that ran four steps made the whole
  move in the first at four times the speed asked, then stood still. A ball at rest on a board
  starting to tilt at 0.6 rad/s, 3 m from the axis (a surface rising at 1.8 m/s), was thrown up
  at 5.2 m/s; in `labirent` it hopped onto the walls. `advance` now cuts each target into one
  piece per step — 1.74 m/s. The same change sent `pinbol`'s ball back into the launch lane,
  where it sat forever, counted as launched; a ball resting at the lane's foot can be launched
  again.
- **A body spawned on a dead body's id inherited its joints (ECS physics bridge).** Physics
  knows a body by its raw ECS id, and a despawned id goes to the very next spawn: despawn a body
  held by a joint and spawn another before the next step, and the new one took over the old
  body's row and was tied to its partner — spawned 15 m away, pulled 5 m in a second. The bridge
  now tracks each id's generation and removes the old body, with its joints, when the id comes
  back as someone else. `tests/joint_recycled_id.rs`.
- **A CCD body a hair from a wall stopped moving along it (`Gjk::speculative_contact`).** Inside
  1 mm the contact's normal was the approach direction itself, so a ball rolling along a rail
  under gravity was given a contact pointing back against gravity — in `pinbol` it hung on the
  launch-lane rail, normal (0, 0.978, −0.208) — and a lone CCD ball on a slope rolled 9 % short,
  its own floor bounces taken the same way. The normal is now the surface's own, measured just
  past it along the approach. `tests/ccd_touching.rs`: 0.025 m and 0.665 m rolled before,
  against about a metre free; both within a few per cent of a body without CCD now.

- **A stock humanoid ragdoll was born apart (`RagdollBuilder::create_humanoid`).** Nine of its ten
  joints were open at spawn — each bone's `local_pos` disagreed with the anchors of the joint that
  holds it, the shoulders by 18 cm — and the lower arms were born inside the torso they do not hang
  from, so every ragdoll snapped and kicked itself on its first step (in zero gravity, still moving
  at 0.11 rad/s a second after spawning from rest). Each bone now sits where its joint's anchors
  meet, the shoulders clear the torso and the legs clear the hands; `spawn_ragdoll` warns about a
  bone authored off its joint. `tests/ragdoll_spawn.rs`.

### Changed

- **`Parent` and `Children` hold `Entity`, not `u32` (breaking).** A link to a dead entity stays a link to
  the dead entity, whoever gets its id next. A list written directly, or a handle kept past a despawn, could
  hide, move or despawn the stranger on the recycled id, and `collect_hidden` did hide one. Walkers check
  `World::is_alive`, or the new `Query::live` where a system has no `World`. `collect_hidden` takes the `World`.
  `descendants_inclusive` leaves dead children out. Scene files are unchanged: they store plain ids and load
  remaps them. To migrate, `Parent(e.id())` becomes `Parent(e)`, and a walk uses `child.id()`.

- **The forward shader uses the environment presets: transparent surfaces, the editor viewport and every
  browser and Android game look different.** The presets lived in the deferred shader alone, and
  `shader.wgsl` lit everything with a fixed warm hemisphere, so one red cube with no sun read red 182
  forward and 104 deferred. Both now share `preset_environment` and the environment BRDF, and come out
  under 8 of 255 apart under every preset. Under the default preset, forward surfaces with little
  direct light get noticeably darker and lose the warm cast.
  `pinbol`'s chrome ball went nearly black on its dark table for the same reason, so the game now sets
  a `Renderer::sky` matching the pale background behind it, and it reads again.
- **The forward shader reads the whole material: textured surfaces look different in the browser, on
  Android, in the editor viewport and wherever they are transparent.** It read the base colour and nothing
  else, so normal, metallic-roughness, emissive and occlusion maps, the UV transform, anisotropy, clear coat
  and subsurface never reached those paths. `surface.wgsl` now evaluates a material for both shaders, and
  each knob and map comes out under 2 of 255 apart forward and deferred. Irradiance volumes reach forward
  surfaces on the desktop path.
  On Android and in the browser a material with anisotropy, clear coat or subsurface takes a second set of
  lit pipelines, because an Adreno 618 pays for those branches even untaken: a cube and a floor hold 64 fps,
  and a clear coat on a floor filling the screen reads 20.
- **Height fog covers every material path: transparent, forward, baked-lit, water and mirrors, and
  `Renderer::fog` now works in the browser and on Android.** It was the deferred shader's alone. Each
  blend mode treats it as it needs: alpha and opaque fade to its colour, additive fades out, multiply
  fades to white. **Baked-lit surfaces are now fogged, by the default preset's fog too**: a game with
  its own lighting sets `Renderer::fog` to choose. Unlit materials keep their exact colour. Particles,
  smoke, GPU physics bodies and the fluid surface and spray stand in it too.

### Added

- **`Entity` is a query term, and `Query::get` takes one.** `Query<(Entity, &Health)>` hands out each row's
  whole handle. `get`, `get_mut` and `contains` take an `Entity` or a raw `u32`: an `Entity` is checked against
  the row, so a dead handle returns `None` even after its id went to someone else, with no lock. Archetypes store
  `Entity` per row, so `Archetype::entities` and the first slice of `iter_chunks` are `&[Entity]`. A table's
  `for_each` got 28 % faster (14.3 to 10.7 µs over 50 000 rows), since a query that never looks at the id no
  longer walks the list. `get` with a raw id and the physics step are unchanged, measured against the old code
  in alternation because a loaded machine moved those numbers by 60 %.

- **`Text::rich`: several colours in one text, and lines that start on their own side.** A span colours the
  glyphs drawn from its bytes, across lines, wraps and right-to-left runs, and `Text::color` still fades the
  whole string. `TextAlign::Start` is the new default: a right-to-left line lines up on the right, and
  left-to-right text stays where it was.

- **Text shaping and bidi.** Arabic letters join, Devanagari vowels reorder and conjuncts form,
  right-to-left and mixed lines are ordered, and marks sit where the face puts them, given a face that
  has those scripts (`add_font_fallback`). `GPOS` kerning now applies, and it is the only kerning Noto
  Sans has, so **existing text changes width slightly**. Latin text gets no ligatures, because Noto
  Sans's `fi` hides the dot that tells i from ı. Recent layouts are remembered: a wrapped paragraph
  costs 0.97 ms the first frame and 0.5 µs after. Adds `harfrust` and `unicode-bidi`; the web build grows
  4.9 % gzipped. Fallback faces are now drawn at the em size of the text's own face (`PositionedGlyph::px`):
  Arabic beside Latin was two thirds as big. Checked by glyph ids and positions and looked at once in a
  desktop frame; not yet in a browser or on a phone.

- **Planar reflections (`PlanarReflection`).** A flat unlit mesh with this component reflects the scene,
  including what the camera cannot see: the scene is drawn again from the camera reflected in its
  plane, clipped at the mirror by an oblique near plane. `reflectance` runs from a mirror to water's
  grazing-angle Fresnel. **It costs one more full draw of the scene per mirror in view** (5.4 → 7.7 ms
  on a nearly empty scene at 1280 × 720, and it scales with the scene); a mirror out of view or seen from
  behind costs nothing. Perfectly sharp; mirrors do not show in each other; plain in split screen and
  in the editor. Not yet run in a browser or on a phone. **On water** (`PlanarReflection::water()` with
  `Material::with_water`), the waves break the reflection up and Fresnel mixes it in where a constant
  sky colour used to be; water without the component is unchanged.
- **Occlusion culling (`Occluder`).** Put it on a wall or a building, and what is completely behind it
  draws nothing, shadows kept. Rasterised on the CPU each view, so nothing pops in late and it runs
  the same in the browser. The frame is byte-identical with and without. On 2 026 spheres of 8 064
  triangles behind a wall: 23.0 → 8.0 ms not casting, 34.2 → 19.4 ms casting. It buys nothing for
  cheap geometry that casts (19 882 cubes: 17.3 → 17.9 ms). A scene with no `Occluder` pays nothing.

- **`World::run_system`: a system, once, now.** From an `on_enter` hook, an exclusive system or a
  test. It runs inside the frame's change window, its `Commands` are applied before it returns, and
  a `Result` goes to the error handler. (A `Schedule` built for it and `run` reopens the window from
  tick 0, and every later system of that frame sees the whole world as changed.)

- **Logical pixels: a HUD is the same size on every screen (`DisplayScale`).** The engine works in
  the frame's pixels, and those are different sizes: a 22 px HUD line was 13 logical pixels on a
  phone, and its size in the browser depended on the render budget. The windowed app keeps a
  `DisplayScale` resource (frame pixels per logical pixel; 1.67 on a Redmi Note 12 Pro, exactly 1
  on an ordinary desktop window), and a screen `Text`'s font, wrap width and pinned margin, every
  `Val::Px` of a layout and a `VirtualStick`'s radius are now logical pixels. A `UiScale::fixed`
  multiplies it, `UiScale::fit` already measures the window, and a `Text::screen` position stays
  a place in the frame. **A high-DPI desktop changes:** its HUDs and layouts grow to their
  logical size, as the platform's scale asks.
- **`SafeArea`: what the system covers.** A resource with each window edge's covered length in frame
  pixels, from Android's content rectangle (the phone's navigation bar: 130 physical pixels,
  measured). `nisanci`'s sticks sit above it, where a thumb reaches them.

- **Android: the games as an installable app.** `scripts/android-apk.sh` builds an APK
  (`demo-android`, cargo-apk) that installs on a phone and opens full screen from its icon —
  `pinbol` today, touch flippers and all, measured on a Redmi Note 12 Pro (Adreno 618, Android 13).
  What it took in the engine:
  - `gizmo_app::android::set_app`: an Android app starts in `android_main(AndroidApp)`, and winit
    builds its event loop only from that handle; `App::run` takes it from there. winit's
    `android-native-activity` feature is on for Android.
  - **The render path is the browser's** there. An Adreno 618's Vulkan driver allows four bind
    groups and the desktop path asks for six (the first APK died in `request_device`). Which path
    a target takes is now its own cfg, `gizmo_forward_only` (wasm32 or Android, set by
    `gizmo-renderer`'s and `gizmo`'s build scripts), instead of `target_arch = "wasm32"`: Android
    takes the browser's pipelines and keeps the desktop's threads, files and timer.
  - **The surface survives the app leaving the screen.** Android destroys the window then; the
    app now lets the surface go on `suspended` and makes another on `resumed`
    (`Renderer::suspend_surface`, `resume_surface`) — before, a game sent to the background came
    back to a black screen. A frame with no surface is skipped instead of panicking.
  - **`nisanci` as an APK too** (`scripts/android-apk.sh nisanci`, `demo-android-nisanci`): 91 fps
    on the phone, both touch sticks, sound through AAudio. One APK per game; both carry the
    project's icon (`media/logo.png`), and CI's `android` job builds both and keeps them.
  - **An app renders at 1280 × 720 pixels' worth**, four times the browser's 640 × 360: an app has
    the GPU to itself, and at the browser's budget an upright phone stretched a 328 × 701 frame 3.3
    times.
  - The C++ runtime is linked on Android (`meshopt` is C++; the first APK could not load:
    `cannot locate symbol "__gxx_personality_v0"`), and the desktop crash dialog (`rfd`), which
    does not build there, is off.

- **`nisanci` in the browser.** `demo-web/?oyun=nisanci` runs the twin-stick arena shooter, the same
  game the desktop binary runs: it moved to `games/` (`games::nisanci::app()`, `self_test()`), as
  `pinbol` did, and `demo/src/bin/nisanci.rs` is now three lines that host it. Its font is
  `Renderer::default_font` (the bundled Noto Sans in the browser) rather than a loader of its own,
  and `games` turns on `audio` for its synthesised shots. On a narrow screen (a phone held upright, about 34° across)
  the camera follows the player sideways, stopping at the arena's edge, where before half the
  arena was off the sides; in a wide window it does not move. A phone has no R or Start, so a touch restarts a
  finished game, once a second has passed since it ended (a thumb still pressing in panic does not
  start the next one unseen); the banner says `dokun: yeniden` once the touch sticks are up.
- **Soft bodies you can drop, stand and stack (`SoftBodyMesh`).** Measured on a 1 m, 10 kg block
  (E = 20 000 Pa) before this: dropped 1.5 m onto the floor it **exploded** inside a second (one
  explicit 1/60 s step is far past what such a material is stable for — E = 1000 did too); resting
  on the floor through short steps it **sank** 0.33 m in ten seconds; and a block dropped on
  another fell **straight through** it, soft bodies meeting only rigid ones. Now:
  - `SoftBodyMesh::stable_substeps(dt)` estimates the body's fastest vibration from its material
    and elements, and `soft_body_step_system` cuts the frame into that many steps (8 at E = 1000,
    32 at 20 000 for that block);
  - a node inside a collider after the sweep is put back on its surface, its inward velocity
    taken out and paid to the body; and a surface the node is moving away from no longer counts
    as a hit (a node leaving the floor was held on it while its velocity climbed);
  - `gizmo_physics_soft::soft_contact`: every node of one body inside another goes back out
    through the face it is falling through, with Coulomb friction, the two sharing the move and
    the impulse by inverse mass — momentum conserved exactly. Without the friction, a block on a
    block slid 0.8 m sideways in five seconds and fell off;
  - `SoftBodyMesh::block(min, size, cells, mass, E, ν)` builds a solid box from cubes cut into six
    tetrahedra the same way each time, so the mesh is conforming. The five-tetrahedra split that
    blocks were built with by hand (`cpu_physics`) is not — half its inner faces read as surface.
    `cpu_physics`'s jelly uses it now, and its `damping = 5.0` (a retention factor: above 1 it
    *adds* speed) is 0.5.
  `tests/soft_solid.rs` — reverting each of the five turns a test red.
- **A soft body is drawn (`soft_body_mesh_system`).** A `SoftBodyMesh` in the world was stepped
  and drawn as nothing but debug lines. Both draw paths now give it the mesh of its surface,
  outward, normals smoothed over the nodes, and a renderer and material the first time.
- **`SpriteImageId::placeholder(n)`** — an image id no renderer hands out, for building a 2D
  scene where there is no renderer: a sprite or tilemap naming one draws nothing. `load_sprite_rgba`
  needs a GPU and the id had no other way in, so a sprite game could not be built headlessly.
- **A `SimpleApp` game plays without a window (`gizmo::simple::HeadlessFrames`).** Hand it a
  world holding the game's scene and call `frame(dt, update)` with the game's own update: the
  hook runs with nothing pressed, then the deferred commands are applied, as in the windowed
  loop. `HeadlessFrames::font()` gives HUD text a font with no renderer. The first headless test
  written as a bare loop skipped the command flush, and `vinc`'s shattered blocks were latched
  broken and never despawned — 0 pieces reported where 9 broke. `SimpleSceneState` is `Default`. It also adds the
  simple scene's defaults (its physics world, `Gizmos`, an asset manager), takes the game's
  plugins (`add_plugin`) and runs their fixed-step and per-frame systems before the hook, as the
  windowed loop does. After the hook it advances the per-frame clocks the draw path advances —
  tweens, colour tweens, typewriters, the screen fade (`systems::render::advance_frame_clocks`, one
  function both call) — because game logic waits on them: `zindan` takes the stairs when its fade
  has gone dark.
- **Pinbol in the browser, with touch flippers (`demo-web/?oyun=pinbol`).** The game moved to a
  new `games/` crate (`games::pinbol::app()`), which the desktop `pinbol` binary and `demo-web`
  both run; on a phone the halves of the screen are the flippers.
- **A font the engine carries (`bundled-font`, default off).** Noto Sans Regular, SIL Open Font
  License 1.1 (`crates/gizmo-renderer/assets/fonts/OFL.txt`), 621 KB. `Renderer::default_font`
  uses it when the machine lends no font — always in the browser, where text had been ASCII-only
  (every Turkish letter blank). `demo-web` turns it on; `text::bundled::{noto_sans, NOTO_SANS,
  NOTO_SANS_LICENSE}`.
- **A chaos test (`gizmo-physics-rigid/tests/chaos.rs`).** From a seed, through the ECS bridge a
  game uses: bodies spawned and despawned every frame (ids recycled constantly), ropes tied
  between them and cut, kicks, CCD switched on and off, in a closed box. After every step nothing
  may be non-finite, outside the box (only a body through a wall could be) or absurdly fast, and
  no joint may name a body that is gone; the same seed twice must give the same world. One storm
  runs in the suite (~50 s unoptimised); three long ones with `--ignored`. Green on its first run;
  it catches the joint cleanup of `remove_body_at` taken out at frame 10.
- **Every game plays itself headlessly (`--test`), all 36.** What it found is under Fixed and in
  `docs/CAPABILITY_GAPS.md` C16ag; besides the engine fixes, `poligon`'s player walked at twice
  his speed (the game drove its character controller a second time), `pist`'s AI stayed stuck on a
  barrier, `kristal_avcisi`'s states and systems are a plugin both runtimes add.
- **`kapi`, `vinc` and `labirent` play themselves headlessly (`--test`).** `labirent`'s
  autopilot now solves the maze — a path search around walls and holes, tilting toward the next
  tile — and found that levels 2 and 3 could never be won: a hole cut every way to the goal. Each
  lost one hole; the test also checks every level has a path. The autopilot's times are not saved
  as records.
- **The games are a gate (`scripts/game-tests.py`).** Every demo with a headless `--test` mode
  plays itself in release, four at a time, with no display in its environment — a binary that
  ignores the flag fails rather than opening a window. CI runs it in the determinism job; 15
  games, 33 s. Until now no gate ran a single one, so a physics change could break a game unseen.
- **`sarmasik`, the thirty-sixth game** — swing across a chasm on ropes: hang, pump, let go,
  catch the next in flight; each grab and release makes and breaks a `Joint::rope` while the game
  runs. `sarmasik --test` lets an autopilot cross headlessly and checks the rope never stretches
  past its length. It found the recycled-id joint under Fixed.
- **`pinbol`, the thirty-fifth game** — a pinball table: gravity tilted 12°, a small fast CCD
  ball, two kinematic flippers swung at 25 rad/s, three bumpers that kick and score.
  `pinbol --test` lets an autopilot flip for a minute headlessly and checks the flippers hit the
  ball and that it never leaves the table through a wall. It found the CCD contact under Fixed.
- **`robot`, the thirty-fourth game** — a two-bone robot arm on a table pushing balls into a
  pocket, its tip following the cursor through `solve_two_bone_ik`; the first use of the engine's
  IK anywhere. `robot --test` lets an autopilot sink all five headlessly (24 s) and checks the tip
  is where it was asked to be (it never strays: 0.000 m). No gap found; `PhysicsMaterial::rolling_friction`
  now says that under the default combine rule one surface at zero makes the pair zero.
- **`topcu`, the thirty-third game** — a cannon that throws a ragdoll at rings on the ground; the
  first game of ragdolls. `topcu --test` fires one ballistic shot headlessly and checks the
  ragdoll is born whole, holds together through the flight and the landing (joints at most 6 mm
  apart), lands near the target and comes to rest. It found the humanoid item under Fixed.
- **`jole`, the thirty-second game** — a tower of jelly blocks dropped from a swinging crane; the
  first game of soft bodies. `jole --test` drops four headlessly and checks the tower stands. It
  found the soft-body items above, and one more: three jellies a few centimetres off centre blew
  the stack apart (nodes at thousands of m/s) because a contact pushed an overlapping node out in
  one go; a push is at most 5 mm now, the rest over the next sub-steps.

- **`ExternalForce` — a push that lasts (`gizmo::physics::components::ExternalForce`).** A force
  and torque applied on every physics step while the component is on the body: an engine, a
  thruster, a steady wind. The body's own accumulators are emptied by each step and a game writes
  them once a frame, so with a fixed-step driver the same push was a different acceleration at
  every frame rate — measured, 10 N on 1 kg for a simulated second gave 5.0 / 10.0 / 10.0 m/s at
  30 / 60 / 144 fps written with `=`, and 5.0 / 10.0 / 24.0 written with `+=`. The component gives
  10.0 at all three (`tests/external_force.rs`). `ExternalForce::at_point` is a force at a point
  as force plus torque.
- **`kayik`, the thirty-first game** — a motorboat race through buoy gates on a lake, side gusts
  rolling the boat; the first game carried by water. `kayik --test` lets an autopilot run the six
  gates headlessly through a gust every four seconds and checks the hull floats at the depth
  Archimedes gives and stays upright. It found the buoyancy item below and `ExternalForce` above.

### Fixed

- **What floats, floats as it should (`FluidZone`).** A zone pushed only on a body whose *origin*
  was inside it, with one force at the centre of mass worked out from the vertical extent alone.
  Measured: a box of density 300 floated **half** under, not at the 30 % Archimedes gives (its
  origin at the surface, where the push switched off); a hull tipped 30° stayed at 30.0° for good;
  a hull spun at 3 rad/s still turned at 2.46 rad/s after 4 s. A non-spherical body is now a
  3×3×3 grid of cells through its local bounds, each displacing its share of the water and
  dragged by its own velocity, **at the cell** — the density-300 box floats 30 % under, the hull
  rights itself (largest tilt 9.8° in the tenth second, 2.2° in the thirtieth) and spinning meets
  the water. A ball is one cell, as before. `tests/buoyancy.rs`; dropping the torque or going back
  to the origin test each turns it red.

## [0.11.0] — 2026-11-04

Eleven weeks of work since `0.10.0`, most of it found by writing games on the engine — thirty of
them now live in `demo/src/bin/`, each with a headless `--test` mode, and each entry below that
came from one says which. The MSRV is unchanged (**1.96**; CI's MSRV job builds the workspace on
it). The minor moves because public signatures did, as they may under `0.x`: read the
**Changed** and **Removed** sections before upgrading.

What arrived, in short:

- **Game layer:** tweens and easing, timers, screen shake and fades, a seeded RNG, save data,
  localisation with plurals, driven state machines (`App::add_state`), deferred bundles,
  `Query::single`, optional components in queries, systems that return `Result`, system chains.
- **UI (`gizmo-ui`):** clicks, scrolling with flicks and a scrollbar, text input, sliders,
  toggles, progress bars, dropdowns, drag and drop, tooltips, z-layers, clipping, grids,
  `UiScale`, tweened boxes, on-screen touch controls, and touch gestures.
- **Rendering:** reflection probes (box-projected, blended, captured by the studio), area and
  sphere/tube lights, light cookies, soft and contact shadows, object motion blur, irradiance
  volumes, a hand-set sky and fog, AgX and PBR Neutral tone mapping, blend modes, font fallback,
  per-tile tints; drawing many objects 52 % cheaper on the CPU.
- **Physics:** a `Breakable` breaks in a game and its debris is drawn and cleared; characters
  push crates and walk through triggers; moving platforms carry them; `KinematicTarget`;
  compound colliders; terrain collides as the surface it draws; joints report their load;
  cloth and rope are drawn, cloth pushes rigid bodies back and rope lies on what it hits.
- **AI:** crowd separation, routes searched in parallel, straight (smoothed) paths, no
  re-search of an unreachable target every frame.
- **Networking:** rollback with game state, time sync and a UDP transport that only takes the
  peer's datagrams; the client-server half is reachable from the facade
  (`network-client-server`) with a wire format, send/receive and the messages reconciliation
  needs.
- **Audio:** fades, reverb, a master limiter, positions/seek, and synthesised sounds.
- **Scripting:** Lua can spawn what it then moves, recolour and re-mesh it, and read the world.

### Added

- **`Renderer::sky` — the sky that lights the scene, by hand.** The light a surface gets from its
  surroundings — ambient and reflections — came from four procedural skies baked into the
  shaders; `Camera::clear_color` and `Renderer::fog` could make the background and the haze any
  colour, but a shiny thing still reflected the preset's sunset. `Sky::gradient(zenith, horizon,
  ground)` (and `Sky::uniform`, `with_intensity`) replaces the preset's sky outright on both
  shading paths: the gradient around a surface's normal lights it, the one along its mirror ray
  (softened toward the average as it gets rougher) is what it reflects; reflection probes still win
  inside their boxes. It is not the background — the docs say to pair it with the clear colour
  and fog. Three vec4s appended to `SceneUniforms` (fixed part 608 → 656 B, light ceiling
  1014 → 1013; every size pin and ENGINE.md updated). Measured with a matte and a metal cube under
  no light at all: the preset leaves them grey (103 106 113 / 83 86 91 deferred), a green sky
  turns them green (31 230 38 / 6 224 7; forward 0 229 0 / 0 251 0), intensity 0 leaves them dark;
  dropping either shader's branch fails the test. Found by `kosucu`, whose gold coins were grey
  under a pale blue sky.
- **`NavAgent::separation_radius` / `separation_weight` (`with_separation`).** How far other
  agents push this one, and how hard, were hard-coded (1.5 m, 1.5): a formation spaced tighter
  than 1.5 m was pushed apart on arrival. Per agent now, defaults unchanged (the step is
  bit-identical for them), in the inspector, and a scene row written before the fields loads with
  the defaults. Tested with two agents walking 1 m apart: the default pushes them apart, a 0.8 m
  radius or a weight of 0 leaves them at 1 m. `komutan` uses 1.0 m for its 1.2 m formation.
- **`Joint::last_force()` / `last_torque()` / `load()`** — what a joint carried in the last step,
  the numbers its `break_force` / `break_torque` are compared with, and the larger of the two as
  a fraction of its threshold (`1.0` breaks). They were `pub(crate)`, so a game could not show how
  close a beam was to giving way. A joint whose bodies are both asleep keeps the last value
  instead of reading 0. Measuring them found the bug below.
- **`Renderer::load_system_font()`** — a font the machine already has: the file `GIZMO_FONT` names
  (with a warning, and on to the next, if it cannot be read), else the first readable one of the
  platform's usual sans faces (`SYSTEM_FONT_PATHS`: DejaVu, Noto, Liberation, Cantarell on Linux;
  Helvetica, SF, Arial on macOS; Segoe UI, Arial, Tahoma on Windows); `FontError::NotFound`
  otherwise, and always on the web. Still not a bundled font — that stays the project's licensing
  call. Twenty demos carried their own copy of the search (Linux paths plus one guess each for
  macOS and Windows, and `duello` a symbol face besides); they call this now. GPU-tested: the
  named file is taken (told apart by the synthetic face's ascent), a bad one falls through to the
  system's; ignoring `GIZMO_FONT` fails it.
- **`VehicleController::four_wheeled(track_width, wheelbase, radius)`** — a car in one call: a
  wheel at each corner, front axle toward −Z (the controller's forward), in the order the wheel
  vector's docs call load-bearing, and `tuning.track_width` / `wheelbase` set to where the wheels
  are (the anti-roll bar and Ackermann read them; a hand-built car that left them at the defaults
  steered as some other car — `pist` did). Every car in the tree had written the same four-corner
  loop. Tested driving: straight is −Z, a positive steering input turns left; putting the front
  axle at +Z fails it. `pist` uses it.
- **`gizmo_core::time::unix_time()`** — wall-clock seconds since the Unix epoch, for what happens
  while a game is closed (crops that grew, energy that refilled) or a save's timestamp. `Time` is
  the frame clock and starts at zero every run; `std::time::SystemTime::now()` works natively but
  panics on `wasm32-unknown-unknown`, so a game calling it directly crashed in the browser. This
  reads the browser's clock there. Doctest.
- **`Color::srgb` / `srgb_u8` / `srgb_hex`** — a colour as a picker, a paint program or CSS gives
  it (sRGB), converted to the linear values the engine's colour slots read. `Color::hex` and
  `rgb8` take their numbers literally, so a palette's dark green came out grey-green; their docs
  now say so and point here. Tested at the fixed points, the linear toe, the power segment and
  the alpha (which passes through).
- **`From` between `gizmo::math::Ray` and `gizmo::physics::Ray`** — the cursor's ray and the
  physics query's were two types with no conversion; `world.raycast(&cursor_ray.into(), …)` works.
- **A `Breakable` breaks in a game, and its pieces are drawn and cleared away.** Nothing ran
  `physics_fracture_system` — not `FixedPhysics`, not `PhysicsPlugin` — so a breakable wall in a
  game never broke unless the game called it by hand; when it did, the debris was bare rigid
  bodies with sphere colliders and no geometry (the wall vanished and nothing fell;
  `advanced_physics` gave every mesh-less body a sphere), each inheriting the wall's `scale`, and
  `Breakable::debris_lifetime` was metadata nobody read, so every piece stayed in the solver for
  good. Now the facade's physics step (`cpu_physics_step_system`, which both drivers run) runs
  fracture; each piece carries a new `Debris` component — its Voronoi cell in its own frame, the
  source id, its age — and is drawn as that cell in the broken body's own `MaterialDesc` from
  the frame it appears (read before the body's despawn lands); pieces have a scale of one and
  are despawned at `debris_lifetime`. Tested with a 50 kg ball dropped on a red box: the box is
  gone, every piece is red with 12+ vertices; with a 0.5 s lifetime none is left a second
  later. Removing the fracture call, the material copy, the scale reset or the ageing each fails
  a test.
- **A character pushes the crates it walks into (`CharacterController::push_force`, 400 N by
  default; `0` turns it off).** The controller treated every collider as level geometry: walking
  into a 10 kg crate stopped the character at it as at a wall (player x 1.20, crate x 2.00 after
  3 s). Now the bodies that stop its sweep are reported (`update_character_with_hits`;
  `update_character` keeps its signature) and `character_controller_system` gives each dynamic one
  `push_force · dt / mass` along the walking direction, never past the character's own speed —
  a light crate goes at walking pace (x 9.57 after the same 3 s, the player at its face), a 500 kg
  one stays put because its friction is more than the push, and kinematic or static bodies are
  never touched. A scene file written before the field loads it with the default. Removing the
  push, the speed cap (the crate reaches 3.55 m/s ahead of a 3 m/s walk) or the serde default
  each fails a test.
- **A character walks through trigger colliders, and says which it is inside
  (`CharacterController::triggers`).** The controller swept against every collider alike, so a
  door sensor (`Collider::with_trigger(true)`) stopped a character as a wall would (x 1.20 in
  front of a sensor at x 2), a sensor slab under its feet was ground, and a character — not in the
  physics world without a `RigidBody` — was never named by `trigger_events()` (0 events in 2 s).
  Triggers are now left out of the sweep, the ground probe and the platform carry, and the ones
  the capsule overlaps after each step are listed: measured, from x 1.20 to 2.80, exactly
  2 ± (0.5 + 0.3). Removing the filter or the record fails a test.
- **Rollback game state: `RollbackSession::with_state`, `advance_with`, `try_advance_with`.** A
  session kept only the `PhysicsWorld`, so a game's score lived outside it, and a goal scored on
  a prediction that a late input then undid stayed counted. `RollbackSession<T, S = ()>` now
  carries `state: S`, snapshotted with the world each tick and restored with it; `apply` may
  change it, and a `StepRule` runs after every step, re-simulated ones included. Tested with a
  push the remote stops after 4 ticks: the prediction crosses the goal line, the real push does
  not, and the peer ends with no goal; not restoring the state fails it. `new` and `advance` are
  unchanged.
- **Rollback inputs are applied in player-id order on both peers.** They were applied local
  first — opposite orders on the two peers — so any `apply` that depended on order (one player's
  restart clearing what the other's input reads) came out differently. Tested by logging the
  calls; local-first fails it.
- **`LoopbackTransport` is `Send + Sync`** (its queues were `Rc<RefCell<_>>`), so a session over it
  can be a `World` resource — a local two-player game over a simulated link.
- **A rope lies on what it falls on (`Rope::step_with_colliders`).** A rope knew the floor at
  `y = 0` and nothing else, so one dropped across a crate fell through it. Free nodes are now
  projected out of spheres, boxes and capsules (the shapes cloth drapes over) by half the rope's
  thickness, losing their velocity into the surface; `rope_step_system` passes the world's
  colliders. One-way, like cloth before it. Tested: a rope dropped across a crate rests on its top
  with its ends hanging; without the colliders it lies on the floor.
- **A `Rope` component is drawn** (`rope_mesh_system`, `Rope::thickness`) — the same gap `Cloth`
  had: the physics step stepped every `Rope` in the world and no draw path knew the type
  (`advanced_physics` kept its rope outside the ECS and put a sphere on each node by hand). Both
  draw paths now give it a square tube `thickness` across along every link, in the entity's own
  frame. Tested (four links → 96 vertices, all within the rope's width of its line).
- **The reference `server/` speaks the protocol a client can reconcile against.** It applied no
  input, sent `InputAck` reliably and an entity-keyed `WorldStateUpdate` unreliably — the shape
  `kovala` showed a client cannot use. It now moves players by their inputs (a documented
  reference step), sends each client `PlayerState`, keys `WorldStateUpdate` by client id, and goes
  through `gizmo-net`'s own codec and `send`/`receive` (its private bincode copy is gone). The
  netcode docs that said nothing in the repository drove the client half now point at `kovala`.
- **`arazi`, the thirtieth game** — a checkpoint race over generated hills: the vehicle model on
  the heightfield terrain, the first time the two met. `arazi --test` lets an autopilot drive two
  minutes headlessly — all five checkpoints, the body never closer than 0.66 m to the ground. It
  found nothing missing.
- **`Renderer::default_font()` and `gizmo::simple::set_text`** — the two helpers every game wrote.
  33 demos carry the same `load_font` (the system font, else the synthetic face) and 16 the same
  `set_text` (write a `Text`'s content only when it changed). Now one call each: `default_font`
  cannot fail the setup, `set_text` returns whether it wrote. The demos keep their copies; new
  games use these. Tested (the font on the GPU path).
- **Agents walk straight lines, not staircases (`NavGrid::find_smooth_path`, `smooth_path`).**
  Routes were raw 8-connected cell centres, so an agent sent anywhere off a row, a column or an
  exact diagonal walked a staircase: on an open grid from (0.5, 0.5) to (9.5, 3.5), 9 waypoints and
  10.3 m against one waypoint and 9.5 m. The route is now straightened — each waypoint a line of
  sight can skip is dropped, the line checked along itself and 0.3 cell to each side so the agent
  keeps room from walls — and `NavAgent` routes come from it. `find_path` is unchanged. Measured
  in a game: `karinca`'s colony carries 1198 pieces in 40 s, up from 748. Tested on an open grid
  and round a wall (the straightened route never crosses a blocked cell). The straightening first drops
  the waypoints in the middle of straight runs, so its line-of-sight scan sees only corners:
  measured on 1000 routes of a cluttered 100 × 100 grid, its cost per route fell from ~33 µs to
  ~9 µs (1000 agents' first frame 13.4 → 10.5 ms).
- **Client-server reconciliation has the pair it needs (`ServerMessage::PlayerState`), a game can
  send its own data (`ClientMessage::Custom` / `ServerMessage::Custom`), and the facade reaches
  this half at all (feature `network-client-server`).** Reconciling replays the inputs after the
  server's ack on top of the state the server had *after that input* — and the protocol only had
  the two apart: `InputAck` (the reference server sends it reliably) and `WorldStateUpdate`
  (unreliably, keyed by entity index, so a client could not find itself). Paired from different
  ticks, the replay starts from the wrong base: an ack for tick 10 with tick 8's state pulls a
  perfect prediction back two steps (a new test in `prediction`). `PlayerState` carries the ack,
  the position and the velocity in one message to that client. The two message enums were fixed,
  so a game could not send a score or whose turn it was; and `gizmo::net` exposed only rollback,
  `client_server` was configured out of every facade build. `kovala` plays on all three: two
  clients reconcile ~300 times each in its headless test with a largest correction of exactly 0.
- **`kovala`, the twenty-ninth game** — tag on an authoritative server with three server-side
  bots; clients predict themselves and interpolate the rest. `kovala --test` runs a server and two
  clients over 127.0.0.1 without a window. It found the items above and below.
- **Client-server messages have a wire format, and the two ends a send/receive pair.**
  `ClientMessage` / `ServerMessage` were serde types with no encoding: a game talking to a client
  had to depend on `renet` and a serializer itself, choose channel numbers and a byte format, and
  keep both ends agreeing by hand. `encode` / `decode` now (bincode `legacy()`, the rollback
  packets' bytes; trailing bytes refused), `NetworkServer::{clients, send, broadcast, receive}`
  and `NetworkClient::{is_connected, send, receive}`, and `NetError::Codec`. No test had connected
  the two ends: `tests/client_server_link.rs` does it over 127.0.0.1 — connect, an input up, a
  world state down — through these calls only.
- **`UdpTransport` takes only the peer's datagrams, and says which port it got
  (`UdpTransport::local_addr`).** Every datagram reaching the port was handed to the session as
  the remote player's input, so anyone who could reach it — or a peer left over from the last match
  on it — could play for the other side. Once the peer's address is known (set, or learned from
  the first packet) others are dropped. And `bind(0)` lets the OS pick a port, but nothing said
  which, so the peer had nowhere to send. The real-UDP path had never been run by a test or a game:
  `tests/udp_session.rs` now plays a session over two sockets on 127.0.0.1 to the hash of the
  same match in one world, and shows a third socket's forged input ignored (it was taken before
  the fix); `itis --test` adds the same match over real UDP to its loopback run.
- **`Cloth::damping`** — the share of its velocity a node keeps over a second; `0.99` (the old
  hard-coded value, still the default, so nothing changes) is next to none. With the cloth pushing
  bodies back an undamped cloth is a trampoline; measured, a ball's height in the fourth second on
  a hammock ranges over 19 cm at `0.99` and 4.6 cm at `0.05`. At `0.05` the ball is at rest by the
  tenth second (this entry said ~5 cm remained for good, "a limit cycle of the coupling" — that was
  the fourth second, a slow bounce still decaying; measured over fifteen seconds 2026-11-04, and the
  test now asserts rest in the tenth). Tested; hard-coding `0.99` again fails it.
- **`file`, the twenty-eighth game** — catch falling fruit in a net you slide along; the net is a
  `Cloth`, the fruit rigid bodies it holds. `file --test` drops ten on a still net headlessly and
  checks all ten are caught. It found the damping item above.
- **Cloth pushes back: a hammock holds a ball (`Cloth::step_coupled`).** Cloth was strictly
  one-way — it draped over rigid bodies and pushed none back — so a 1 kg ball dropped 0.8 m onto a
  hammock went through it to the floor, the cloth parting around it. `cloth_step_system` now does
  what `soft_body_step_system` did: reads the bodies' mass and motion (`collect_rigid_reactions`),
  resolves each node contact against the body's velocity at the contact instead of a wall at
  rest, and pays the body `−m_node · Δv` (with the angular part) through
  `apply_reaction_impulses`. Static colliders keep the exact old arithmetic, and `Cloth::step` is
  the one-way step as before. Tested with 1 kg and 5 kg balls on a pinned hammock; dropping the
  payment puts both on the floor. Not done: the cloth has next to no internal damping, so a ball
  keeps bouncing on it at about the speed it arrived with — energy kept, not gained (measured).
- **A `Cloth` component is drawn.** The physics step simulated every `Cloth` in the world and no
  draw path knew the type; the cloth did not even keep the grid width that turns its nodes back
  into a surface (`cloth_demo` kept its cloth outside the ECS and built its own GPU mesh in a
  render hook). `Cloth::grid_size` and `Cloth::surface_triangles` (whole cells only, so a tear is
  a hole) now, and `gizmo::systems::cloth_mesh_system` — called by both draw paths — writes both
  faces of it as the entity's `MeshData` every frame, adding a renderer and a white material the
  first time. Tested in the soft crate and the facade; drawing torn cells fails both.
- **`makas`, the twenty-seventh game** — cut a marked region out of a hanging curtain with the
  mouse; `makas --test` cuts an octagon around it headlessly and checks it fell and the rest
  still hangs. It found the item above.
- **`karinca`, the twenty-sixth game** — an ant colony of 600 `NavAgent`s; walls the player drops
  re-route the whole colony on one frame. `karinca --test` runs 40 s headless. It found the two
  AI items below.
- **A crowd's routes are searched in parallel, and an unreachable one is not searched for every
  frame.** Every route search ran on one thread inside the steering loop, so a crowd that got a
  target on one frame paid them all at once; and an agent whose target was walled off cleared its
  path on the failed search, which counted as "route used up" and forced another search on the
  next frame, for ever. The navigation pass now decides (in agent order), searches (in parallel
  on native, `rayon`; in sequence on wasm and for fewer than 16 requests) and then steers — the
  routes are the ones a search of each gives, the same on every run — and a failed search waits
  for the schedule, a wall change or a target move (`NavAgent::route_failed()` tells a game).
  Measured on a 100 × 100 grid with 1500 walls, the frame every agent gets a new target / the
  median frame: 1000 agents 44 → 8.4 ms / 2.9 → 0.88 ms; 2000 agents 86 → 17 ms / 4.8 → 1.8 ms;
  4000 agents 168 → 106 ms / 10.4 → 7.5 ms. Tested for the routes and their determinism, and for
  the retry (the old rule shows 29 searches in 30 frames).
- **An entity script has the world too (`ScriptEngine::update_entity_in`).** `on_entity_update`
  ran without it, so `entity.spawn` returned `nil` there and `physics.ground_at` did not exist —
  only the global `on_update` had them. The play loop now calls `update_entity_in`, which runs the
  hook inside the same two windows; `update_entity` is unchanged. Tested both ways; dropping the
  windows fails it.
- **`yilan`, the twenty-fifth game** — snake with every rule in Lua, run through the facade's
  `PlayLoop`; `yilan --test` lets the script play itself and checks the board. It found the
  scripting items below.
- **Lua can make what it then moves: `entity.spawn` returns the new id; `set_mesh`, `set_color`;
  the host reads and sets a script's globals; a script can be loaded from a string.** During
  `on_update`, `entity.spawn` / `spawn_prefab` reserve the entity from the world's allocator and
  return its id (they returned nothing, so a script could not move, colour or destroy what it had
  made); commands naming that id in the same frame land on it (`ScriptCommand::SpawnReserved`).
  `entity.set_mesh(id, key)` gives it a `MeshSource`; `entity.set_color(id, r, g, b[, a])` is handed
  to the host, and the play loop makes it the entity's `MaterialDesc` — a script-spawned entity with
  both is drawn. `ScriptEngine::get_global` / `set_global` read and write a script's own globals as
  `ScriptValue`s (the host had no way to read a script's score), and `load_script_source` loads a
  script from text (`include_str!`). Tested in the scripting crate and the play loop; running the
  scripts outside the reserving window makes the id tests fail.
- **Editing a `MaterialDesc` at run time recolours the object.** The per-frame sync rebuilt every
  description from its live `Material`, so a game that recoloured through the description — `kapi`'s
  plate lamps, `kopru`'s beams going red under load — had the edit undone before it was drawn: those
  two features never showed, and nothing said so. The sync now tells which side was edited (a
  hidden copy of the description as it last left it) and carries the edit the other way: an edited
  description is drawn, an edited material is saved. A description naming a new texture drops the
  material so it is rebuilt with that texture. GPU-tested both ways and for the texture; the edited-
  description test failed before the fix.
- **`golf`, the twenty-fourth game** — three holes on a generated hilly course, built in memory
  from `terrain_triangles` and `terrain_collider`; `golf --test` plays them with an AI and checks
  the ball never sinks into the ground. It found the terrain item below.
- **A terrain collides as the surface it draws.** Its collider was a box, `width/2 ×
  max_height/2 × depth/2` about the entity, while the mesh runs from 0 to `max_height` — every
  body on a terrain rested on a flat lid at half its tallest hill, floating over the valleys and
  sunk into the peaks. It is a `Collider::heightfield` of the same samples now
  (`gizmo::systems::terrain_collider`, used by the game's frame and by the studio alike), and the
  mesh is split along the heightfield's own cell diagonal — it used the other one, so even with
  the right collider a sloped cell was drawn and hit as different triangles. The triangle list
  is `AssetManager::terrain_triangles`, buildable without a GPU. A scene saved with the old box
  gets the heightfield on load; a box the author chose stays. Tested: every drawn triangle is a
  collider triangle, and a ray down inside each one lands at the drawn height; the old diagonal
  or a wrong height scale fails both.
- **`SceneData::of_entities` / `SceneData::instantiate` — part of a world as a scene.**
  `SceneData::save` writes the whole world, camera and HUD included, so a game saving its level
  that way gained a camera on every load; `serialize_entities` took a chosen set, but
  `SceneData` is `#[non_exhaustive]` and a game could not build one from it except field by
  field on a `default()`, with the joints left out. `of_entities(world, ids, registry)` keeps the
  joints whose two bodies are in the set; `instantiate(world, registry)` spawns it and re-points
  them at the new ids (shared with `load_into`). Tested with four bodies, two joints and a
  three-body part; dropping the filter or the joint re-pointing fails it.
- **`atolye`, the twenty-third game** — a building sandbox that saves and loads its level as a
  scene; `atolye --test` round-trips 30 blocks without a window. It found the item above.
- **`itis`, the twenty-second game** — a two-player shove match over `RollbackSession`: local,
  UDP, or `itis --test`, which plays 1500 ticks over a lossy, laggy link with a late start and
  checks both peers end on the real match. The first game on the netcode; it found the items
  above and the time sync below.
- **Rollback time sync: `RollbackSession::frames_ahead` / `try_advance` / `poll_remote`.** The
  session never waited for its peer — it predicts — so nothing kept two peers' clocks
  together: one that started 50 frames earlier stayed 50 ticks ahead, every remote input
  reached it past the rollback window, and the two never agreed again (measured: different
  hashes after a 50-frame late start against a 32-tick window). `frames_ahead()` is how far
  this peer has simulated past the newest remote input; `try_advance(input, apply, max_lead)`
  advances only while that is within `max_lead`, otherwise polls and returns `false`. With it
  the same late start ends on the same hash as both peers' real run. Skipping the hold, or not
  tracking the remote tick, fails the tests.
- **A simple scene has `Gizmos`.** `with_simple_scene` inserted no `Gizmos`, so a game's
  `get_resource_mut::<Gizmos>()` came back empty and every `draw_line` went nowhere without a
  word. An empty one is inserted now unless the setup brought its own; nothing draws into it on
  its own, so no picture changes. Tested, and removing the insert fails it.
- **`vinc`, the twenty-first game** — demolition with a crane: drive the hook, swing a 300 kg
  ball on a rope into a building of breakable blocks, bring four fifths of it down in 45 s. It
  found the fracture and `Gizmos` items above.
- **`kapi`, the twentieth game** — a box puzzle: push crates onto pressure plates and the doors
  of their group sink into the floor; stand on a plate and it opens only while you stay. It found
  the two character items above (pushing, triggers).
- **`gizli`, the nineteenth game** — a stealth game: guards patrol, their vision cones are rebuilt
  every frame from rays against the walls, suspicion fills while you are seen. It found the four
  items above.
- **`bostan`, the eighteenth game** — a garden that grows while the game is closed: plant, wait,
  harvest, buy dearer seeds and watering; planting times are wall-clock and saved, so the next
  launch counts what ripened. It found the two items above.
- **`kopru`, the seventeenth game** — bridge building: click beams between grid nodes, then a
  120 kg ball tries to cross; beams turn red with their joints' `load()` and joints past their
  threshold snap. Its three gaps — the unreadable joint load, point joints breaking at half their
  rating, a despawned body's joints catching the next owner of its id — are fixed (see above).
- **`pist`, the sixteenth game** — a three-car, three-lap race on a stadium track with barriers,
  driven by the engine's own vehicle model (`VehicleController`), a chase camera and a minimap in
  the corner. Its two gaps — cars that did not move under `FixedPhysics`, and the minimap
  blacking out the main view — are fixed (see Fixed).
- **`komutan`, the fifteenth game** — a small real-time strategy skirmish: box-select units with
  the mouse, right-click to march them in a square formation, they fire at what comes into range;
  twelve against fourteen. Health bars are UI nodes placed over each unit with
  `world_to_screen` every frame.
- **`pointer::world_to_screen(world, point)` and `Camera::world_to_screen`** — the pixel a world
  point is drawn at, `cursor_ray`'s inverse: what a box selection tests units against and where a
  health bar goes over a 3D thing. Top-left origin like `Input::mouse_position`; `None` behind the
  camera; offset into the camera's viewport in split screen. Tested as the inverse of the cursor
  ray at three cursors in two window shapes, behind the camera, and in a right-half viewport;
  dropping the behind-camera test, the y flip or the viewport offset fails it.
- **`Display::Grid` in `gizmo-ui`.** Explicit tracks (`GridTracks` of `GridTrack::{Px, Percent,
  Fr, Auto}`, up to 16 per axis, held inline so `Style` stays `Copy`), one size for implicit rows
  and columns (`grid_auto_rows` / `grid_auto_columns`), and placement by line, span, or both
  (`GridPlacement`); the gaps are `row_gap` / `column_gap`. taffy's grid algorithm had been
  compiled in all along and unreachable. `birlestir`'s six-column field was a *wrapping row* whose
  width was set to six cells and five gaps — the column count hidden in an arithmetic that a
  changed cell size would have broken silently; it is a grid now. Tested through the layout
  system (pixel, `fr` and percentage tracks, gaps, implicit rows, a span, a line, a line with a
  span, explicit rows); breaking any one of eight conversions fails a test. **Breaking for a
  `Style { .. }` literal written without `..Default::default()`** — six fields were added.
- **`world_matrix(world, entity)` / `world_position` — where an entity is now.** In game code
  `GlobalTransform` is a frame behind: propagation runs after the update, so an entity spawned
  this frame still holds the default (the origin) and the child of something that moved this
  frame is where it was. A collision test against freshly spawned obstacles reads them all at the
  origin. These walk up `Parent` and compose this frame's `Transform` fields; `None` where
  propagation would not reach (no `Transform` up the chain, a dead parent id, a cycle). In the
  prelude. Tested against propagation on a moved, turned, scaled chain (equal after it runs, ahead
  of it before), and on each broken chain; composing in the wrong order or treating a dead parent
  as a root fails them. `kosucu`'s road chunks sit at their own z now and it reads its obstacles
  through it.
- **`kosucu`, the fourteenth game** — a three-lane endless runner: the road is spawned ahead and
  despawned behind in 30 m chunks, the speed climbs, swipes work on a touch screen. Memory held at
  89 MB over three minutes of the autopilot spawning and despawning ~75 entities a second.
- **`KinematicTarget` — a kinematic body driven to a pose.** A game knows where a tilting board,
  a door or a lift should be; turning that into a `Velocity` was its job, and with a fixed-step
  driver it was wrong, because a frame runs zero, one or several steps. Now the physics step sets
  the velocity that reaches the target *in that step* (so what rests on the body is carried by
  the motion — the centre-of-mass offset of a turn included), and puts the body on the target
  exactly afterwards; an unchanged target holds it still. Ignored on a body that is not kinematic.
  Tested: one step to arrive, held exactly for sixty, the step's velocity being the motion, a
  dynamic body ignoring it, a tilting board rolling the ball on it downhill and keeping it on;
  dropping the velocity or the landing each fails a test. Found writing `labirent`, the
  thirteenth game (a marble maze).
- **`Collider::compound([(Transform, Collider), …])`** — one collider from several shapes. Writing
  the `Compound` variant by hand meant boxing every shape (`tilemap_collider` said so in a comment
  and now uses this).
- **Font fallback: `Renderer::add_font_fallback(font)`** (`FontLibrary::add_fallback`). A
  character a text's face does not cover was drawn as that face's "missing" glyph — `duello`'s
  shield ⛨ came out as DejaVu's empty box, and the first version wrote "Kalkan" instead. Faces
  added to the chain are tried in order for each such character; the text's own face keeps every
  character it has, line height stays its own, and kerning applies only within one face.
  `PositionedGlyph` carries the face its glyph comes from (`font`), which the atlas is keyed by.
  Tested with two synthetic faces covering different characters (`synthetic_face_drawing`): the
  missing one comes from the fallback at the same advance, the chain rejects unknown and repeated
  ids, a face does not fall back to itself; inverting the coverage test fails it.
- **Moving and fading UI boxes: `gizmo::ui::UiTransform` and `UiTween`.** A box's place comes
  from its `Style`, recomputed by layout every frame, so sliding a card from the deck to the hand,
  letting a dragged item follow the pointer or sending it back meant rewriting `inset`s by hand
  (`birlestir` turned its dragged item `Absolute` for it). `UiTransform { translation, opacity }`
  is applied after layout, like a CSS `transform`: the box and its children are drawn **and
  hit-tested** where it moves them, siblings do not reflow, and the translation is in layout
  pixels (scaled by `UiScale`); the opacity multiplies the alpha of the box's background, its
  extra parts, its text and everything under it. `UiTween::translation(to, s)` / `opacity(to, s)`
  (`and_…`, `with_ease`, `with_delay`, `is_finished`) eases it on real time from wherever it is
  when it starts, landing exactly; an element without a `UiTransform` is given one. Tested on the
  delay and its overrun, starting from a value moved meanwhile, exact landing, an overshooting
  curve keeping opacity in range, the layout (children follow, siblings stay, ×2 scale), the
  inserted transform, and inherited opacity; four mutations, four failures. Found writing
  `duello`, the twelfth game (a card duel).
- **`Ease` lives in `gizmo-math` now** (`gizmo_math::Ease`), so `gizmo-ui` eases with the same
  curves without depending on `gizmo-animation`; `gizmo_animation::tween::Ease` re-exports it and
  every existing path still compiles.
- **`Query::entity` on every query**, not only read-only ones: it reads no component.
- **`gizmo::ui::Tooltip`.** `Tooltip::new("…")` on any element with an `Interaction`: after the
  pointer rests on it for `delay` seconds (0.5 by default, real time) with no button held, the
  facade draws the text beside the pointer — light on a dark box, in the element's own `Text`
  font and size (scaled with `UiScale`), `\n` for lines, wrapped at 320 layout pixels, flipped to
  stay in the window, above every UI layer and under an open dropdown list. Keyboard focus alone
  does not show it; leaving, a press (either button) or an empty text hides it. `birlestir` built
  its own first — an absolute node moved to the pointer each frame — and uses this now. Tested on
  the delay, following, leaving, both buttons, empty text and focus (five mutations, five
  failures), the box placement, and on the GPU (a dark box with light glyphs beside the pointer,
  nothing changed elsewhere).
- **`gizmo::ui::UiScale` — a layout that fits the window.** `Val::Px` was always a window pixel,
  so `birlestir`, laid out for 1280×720, did not fit the 472×492 window a tiling window manager
  gave it. Insert `UiScale::fit(1280.0, 720.0)` and the layout is scaled to the window every frame
  (the tighter axis decides, up or down), or `UiScale::fixed(k)` for a plain factor. The layout
  is computed in layout pixels (window ÷ factor) and every `Node` is written in window pixels, so
  hit testing, drags, drop targets and drawing need nothing; a `Scroll` offset stays in window
  pixels, its extent scaled. A `Text` on a UI node is drawn at the factor too (font and wrap
  width). Tested: sizes, padding, a percentage width, a `fit` following a resize, a scrolled list
  at ×2; dropping any of the four conversions fails it.
- **Drag and drop: `gizmo::ui::DropTarget`.** What a dragged item was let go over could not be
  found by asking what is under the pointer — the item follows the pointer, so it is what is
  under it, and every slot beneath reads `Interaction::None`. `ui_drop_system` (after
  `ui_drag_system`) finds the target holding the drag's position and answers on both ends:
  `DropTarget::hovered_by()` / `dropped()`, `Drag::over()` / `dropped_on()`, the drop for the one
  frame of the release. The highest `ZIndex` layer wins, then the smallest of nested targets; a
  target clipped out of its `ClipContent` / `Scroll`, one with no size, and the dragged element
  and its subtree never count. Tested on hover, drop, one-frame drop and letting go over nothing,
  and on each tie-break; dropping the subtree exclusion, the area order, the layer order or the
  clip check each fails a test. Found writing `birlestir`, the eleventh game (a merge garden).

- **A master limiter: `AudioManager::set_limiter(Some(Limiter::default()))`.** Every sound is
  summed by one mixer and the sum had no ceiling: eight sounds at 0.6 peak near 4.8, and the device
  clips it into a crackle. A brick-wall limiter now sits on the sum (instant attack, so no sample
  passes the ceiling; a release, 100 ms by default, so it does not buzz; one gain per frame, so the
  stereo image holds). Bit-exact while the mix stays under the ceiling, and off by default.
  `take_limiter_gain()` reports the deepest reduction since the last call. To get a sum it could
  sit on, every player now connects to a mixer the manager owns, fed into the device's. **That bus
  needed a silent infinite input:** an idle rodio mixer reads as a finished source and is dropped
  for good, so on a real device the first silence unplugged it and every later sound played
  nowhere (measured: removing the keep-alive fails the device test). Tested offline (eight in-phase
  voices limited to ≤ 0.89 with L/R balance exact, under-ceiling and off both bit-exact, the bus
  passing a two-sound sum unchanged after 4 800 idle samples, the release holding then letting go)
  and on hardware; each of three mutations fails a test. `poligon` turns it on for rapid fire.
- **`Query::single` / `Query::single_mut`** — the one matching row, or a
  `QuerySingleError::{NoEntities, MultipleEntities}` saying why there is not exactly one. For *the*
  player or *the* camera, a `for` loop silently runs no body before the spawn and lets the last of
  two matches win; this names both cases. Per-row filters apply as in `iter`, at most two rows are
  walked, and a refused `single_mut` marks neither row changed (tested; dropping the second-row
  check fails both tests).
- **Text pinned to the window: `Text::pinned` / `TextSpace::Pinned`.** `TextSpace::Screen` is
  absolute window pixels, so a title centred for 1280×720 is off screen in a smaller window — the
  new game `kristal_avcisi` opened at 472×492 under a tiling window manager and its menu had no
  text. `Text::pinned(content, font, size, anchor, offset)` puts the text's `anchor` on the same
  point of the window (`Center` centres it, `TopRight` hangs it from that corner) plus `offset`
  pixels, and follows resizes; `Text::pinned_at(content, font, size, at, offset)` pins to any
  fraction of the window (`TextSpace::Pinned { at, offset }`), and
  `TextSpace::screen_point(viewport)` is where it lands. A UI `Node` on the same entity still wins.
  `text.rs` and `kule_yikici` drop their per-frame repositioning from `WindowInfo`. Tested at two window sizes — an absolute reading passes at
  one and fails at the other (mutation-checked).
- **Deferred bundles: `Commands::spawn_bundle` and `EntityCommands::insert_bundle`.** The
  `Commands` twins of `World::spawn_bundle` / `World::add_bundle`: one queued command that spawns
  and fills the entity in one archetype move, instead of one `insert` (and one move) per
  component. Tested for "nothing before the flush, everything after" and for a dead entity being
  left alone; dropping the bundle in the queued command fails the first.
- **A seeded RNG: `gizmo_math::Rng` (in the prelude).** SplitMix64 — every seed valid, the same
  sequence on every platform — with `range(a..b | a..=b)` over `f32`, `i32`, `u32`, `i64`, `u64`
  and `usize` (integer ranges by Lemire's multiply-high with rejection, so no modulo bias),
  `f32`/`f64` in `[0, 1)`, `signed`, `bool`, `chance(p)`, `pick`, `shuffle` (Fisher–Yates),
  `unit_vec2`, `unit_vec3` (uniform in area), `in_unit_sphere`, `in_box`, `fork`, and
  `with_stream(seed, stream)` for one stream per (frame, entity) without the `seed + stream`
  collisions. No `f64` ranges on purpose: a second float impl makes a literal range fall back to
  `f64`, which broke all four call sites converted to it. Pinned to the reference SplitMix64
  outputs for seed 0; uniformity, half-open bounds and sphere uniformity are tested and
  mutation-checked. The private xorshifts in `spotlight`, `parallel_query`, `change_detection`,
  `kristal_avcisi` and the particle emitter are gone — the emitter's sparks draw different (equally
  jittered) values than before, same frame still replays the same.
- **Materials without a GPU: `MaterialDesc::new()` and every `with_*` builder.** A description
  had no constructor or builder, so making one where there is no device — an `on_enter` hook, a
  system — meant writing thirteen fields. The builders are now one macro expanded on both
  `Material` and `MaterialDesc`, and `Material::new` is `MaterialDesc::default()` over a bind
  group, so the two cannot drift. Spawned beside `MeshSource` and `MeshRenderer`, the draw path
  builds the mesh and the material the next frame — a GPU test draws such an entity and fails
  when the description is not resolved. `MaterialDesc` and `MeshSource` are in the prelude.
- **Geometry made in code, without a GPU: `MeshData`.** A triangle list (`MeshData::new`, or
  `extrude`, `sweep`, `sphere`, `cylinder`, `cone`, `capsule`) the asset loader uploads the first
  frame its entity has no `Mesh` — so an `on_enter` hook or a scheduled system can spawn an
  extrusion or a generated chunk, not only a `MeshSource` primitive. Clones share one upload (keyed
  on the allocation; `AssetManager::mesh_from_data`), and `garbage_collect` drops uploads nobody
  draws. GPU-tested end to end — not drawn before the loader, drawn after; disabling the upload
  fails it — and for sharing. In the prelude. `kristal_avcisi`'s crystals are an extruded star.
- **Built-in primitive meshes are uploaded once: `AssetManager::primitive_mesh`.** The asset
  loader built a fresh mesh for every `MeshSource("sphere")` (or cube, plane, …) entity, so a
  hundred described spheres were a hundred identical vertex buffers. Each primitive key is now
  cached under `primitive/<key>` — the prefix `garbage_collect` already kept alive for a cache
  nothing filled. GPU-tested (same buffer twice, survives collection); disabling the cache fails
  it.
- **`lobut` — a bowling game on real rigid bodies**, and what its first run found (all three
  closed; `docs/CAPABILITY_GAPS.md` §C11):
  - **A `RigidBody` without a `Velocity` is simulated.** The ECS bridge gathered
    `(RigidBody, Transform, Velocity)`, so a static floor written without a velocity was not in
    the world — silently; every body above it fell. A static body now joins with zero velocity; a
    moving one is given a `Velocity` via the command queue and simulated from the next frame.
  - **Inertia comes from the collider.** `RigidBody::new` stores a `(1,1,1)` placeholder
    (`RigidBody::UNSET_INERTIA`) that the ECS step now replaces with the collider's tensor on the
    first step and writes back; a hand-set inertia is kept. Before, a 20 cm ball turned ten times
    too hard, never rolled and lost 80 % of its speed in 1.5 s; now it rolls at 6.77 m/s against
    the textbook's 6.80. **Behaviour change** for every ECS body that relied on the placeholder;
    bodies added to a `PhysicsWorld` directly are unchanged, as are the determinism gate's hashes.
  - **`with_simple_scene` keeps a `PhysicsWorld` the setup inserted** — it used to insert its own
    afterwards, unconditionally, so a game's own gravity was silently replaced.
  - **`MeshSource("cylinder")` and `"cone"`**, sized like their colliders, and
    `AssetManager::PRIMITIVE_MESH_KEYS` as the one list of primitive keys (the studio's
    missing-asset check now uses it instead of its own copy).
- **Keyboard focus scrolls into view**: moving the focus with the keys or the d-pad onto an item
  outside its `Scroll` scrolls the list just enough to show it.
- **Per-tile tints: `Tilemap::set_tint`** — fog of war without a dimmed copy of every tile. Found
  by `zindan`, a turn-based dungeon crawler (new demo) built on one `Tilemap`.
- **Held keys repeat in menus: `HoldRepeat`** (`gizmo::core::input`) — fires on the press, then
  after a delay, then at an interval. `UiNavigation`'s arrows and d-pad repeat through it, and so
  do sliders and dropdowns stepped from the keyboard.
- **Flicking lists**: a finger on a `Scroll`'s content scrolls it past an 8 px slop (cancelling the
  tap on the item under it) and flings it, decaying; a tap still taps; the mouse is unaffected.
- **Select lists: `gizmo::ui::Dropdown`** — opens below its button, drawn above every UI layer,
  takes the pointer while open, steps with ←/→ while focused. `menu` has a difficulty list.
- **`Scroll` has a scrollbar** — drawn while something overflows, its thumb dragged by the mouse
  or a finger; its strip does not pass presses to the list items under it.
- **Reverb: `AudioManager::set_reverb`** (`gizmo::audio::reverb::Reverb::{room, hall, cave}`) —
  Freeverb inside every source, live on sounds already playing, bit-exact when off, tails that
  ring past the sound's end. `poligon` plays in a hall (V toggles).
- **`ProgressBar` and `Toggle`** (`gizmo::ui`): a bar filled to a value, and an on/off switch
  flipped by every click (mouse, finger, Enter, gamepad), both drawn by the engine.
- **Drawing many objects is 52 % cheaper on the CPU.** 60 000 drawn cubes: `default_render_pass`
  25.0 → 11.9 ms. The transform sync no longer stamps every `Transform` changed every frame
  (`Changed<Transform>` now means something), and propagation's visited set is a bitset. The per-object motion history (object motion blur) was a `HashMap` swept every
  frame — now a slot per entity id; the batch map uses FxHash instead of SipHash; the batcher no
  longer clones three `Arc`s per drawn object. Frustum tests skip the n-vertex they discarded.
- **Plurals: `Locale::format_count` and `LocalizedText::with_count`** — `key.one` / `key.other` by
  the count, the forms from one language only.
- **`Typewriter`**: a `Text` shown a character at a time (its localized string too), restarting on
  a new string; `skip()`, `just_finished()`. `menu`'s announcements use it.
- **Touch gestures: `Input::pinch`, `two_finger_pan`, `swipe`.** `kale` zooms with a pinch (or the
  wheel), pans with two fingers, and places towers on release so a gesture does not drop one.
- **Where a sound is: `AudioManager::position`, `seek`, `duration`** — and sounds can seek at
  all: the `Muffle` filter now forwards seeks, loops use the engine's own seekable `Looping` source
  instead of rodio's `repeat_infinite` (whose buffer cannot seek), and decoders are built knowing
  their length (symphonia refused random access without it). Found by `ritim`, a rhythm game
  (new demo) that times its notes by the music's position.
- **On-screen touch controls: `gizmo::ui::VirtualStick` and `VirtualButton`.** Each claims the
  finger that lands on it and follows it until it lifts, so two thumbs play at once; the mouse
  stands in without fingers. `nisanci` is playable on a touchscreen.
- **Tween delays.** `Tween::with_delay` / `ColorTween::with_delay`: wait, then start from where
  the entity is at that moment. Found by `mucevher`, a match-3 puzzle (new demo), whose board fills
  column by column.
- **Localisation: `Locale` and `LocalizedText`** (`gizmo::app::locale`, in the prelude). JSON
  string tables per language, fallback to the first language then the key, `{name}`
  placeholders, `missing()`, `system_language()`; a `LocalizedText` beside a `Text` shows the
  current language's string, resolved at draw time so a switch relabels everything at once.
  `menu` is bilingual.
- **UI sliders: `gizmo::ui::Slider`.** On a `ButtonBundle`: dragged (captured) or stepped with
  ←/→ and the d-pad while focused, `just_changed` / `just_released`; the engine paints its fill
  under the label. The menu's volume is one.
- **UI drags: `gizmo::ui::Drag`.** Opt-in on any element: starts on a press that begins on it,
  follows the pointer anywhere until the release (captured), reports the drop for one frame.
- **Touch input.** `WindowEvent::Touch` was dropped, so nothing could be pressed on a phone or a
  touchscreen. `Input::on_touch` / `touches()` / `touch(id)` / `primary_touch()`; the first finger
  drives the mouse (cursor + left button), so UI clicks and mouse-written games work under a
  finger unchanged. `demo-web`'s canvas sets `touch-action: none` so the browser does not take the
  finger for a pan.
- **Building a renderer is ten times cheaper after the first.** Composing the eighteen shaders
  (naga_oil `#import`/`#ifdef`) was 0.99 s of a 1.1 s headless construction; the result is now
  cached for the process, keyed by source, label and defs (a second renderer: 1.1 s → 0.11 s),
  and `naga_oil` + `regex` build optimised in the dev profile (the first: 2.4 s → 1.8 s). The
  ignored GPU tests of `gizmo` went 288 s → 100 s, its regular ones 82 s → 35 s, and the whole
  suite's run 423 s → 312 s. Debug builds of every demo start faster for the same reason.
- **A missing mesh fails once.** An unknown `MeshSource` key (a typo for a primitive, a file that
  is not there) used to retry the disk, log and upload an empty buffer for every entity naming
  it; the failure is now cached until nothing holds it, and the error lists the primitive keys.
  Found by `nisanci`, a twin-stick shooter (new demo).
- **`ScreenFade`** (`gizmo::renderer::screen_fade`): a colour over the whole frame, above every
  UI layer — `fade_out`/`fade_in` for scene changes, `flash` for hits, `just_finished` to swap a
  level behind black. Advanced on the real frame time by both draw paths.
- **Screen shake: `CameraShake`.** On a camera, `add(trauma)`; the shake is a smooth noise scaled
  by trauma² and wears off at `decay` per second. The draw path applies it to the frame being
  drawn and puts the camera back exactly afterwards, so game code, aim rays and the audio
  listener never see it. `poligon` uses it.
- **Audio fades, and a game's `AudioManager` is ticked.** `fade_to`, `fade_out` and
  `crossfade` (menu → level music); `AudioManager::tick(dt)` advances them. `gizmo-app`'s frame
  loop now ticks an `AudioManager` resource every frame — before, nothing did unless the opt-in
  3D audio system was registered, so finished sounds were never collected (a sink and a route
  leaked per sound played) and a volume change never reached a sound already playing.
- **`Timer`** (`gizmo::core::Timer`, in the prelude). A once or repeating countdown ticked with
  the frame's `dt`: `tick` returns how many periods the step crossed and keeps the remainder, so
  a spawner's pace no longer depends on the frame rate the way the hand-written
  `t -= dt; if t <= 0 { t = period }` it replaces in `balon` and `kale` did.
- **UI scrolling: `gizmo::ui::Scroll`.** A node carrying it moves its children by its `offset`,
  clamped by the layout to how far they reach past its box (padding kept at both ends), and
  clips them like `ClipContent`; the mouse wheel scrolls the innermost one under the cursor by
  its `speed`. Its direct children do not flex-shrink, so a long list stays long. A button
  scrolled — or clipped — out of its panel is no longer hovered or clicked where its box would
  be; that applies to `ClipContent` too. `ui_layout` has a twelve-row list in a six-row box.
- **Text input: `Input::typed_text()` and `gizmo::ui::TextInput`.** The characters typed this
  frame as the layout wrote them (`ş`, capitals, repeats; control characters dropped), and a text
  field widget — click to focus, type, Backspace, Enter to submit, Escape or a click elsewhere to
  leave — whose `Text` content is its placeholder and whose value the draw path shows, with a
  caret while focused. A focused field keeps the keyboard from `UiNavigation`. The menu demo
  asks for a name and saves it.
- **UI layers: `gizmo::ui::ZIndex`.** A node's layer, inherited by its descendants. The overlay
  paints layer by layer — backgrounds then labels — so a panel in front hides what is behind it;
  before, every background was under every label. Only the front layer under the cursor is
  hovered and clicked. Screen sprites keep their place between layer 0's backgrounds and labels,
  so a UI without `ZIndex` draws exactly as before. GPU-tested with two overlapping boxes in both
  orders (a first version of the test passed with layers disabled, through archetype order, and
  was rebuilt to fail then).
- **Absolutely-positioned UI roots honour their `inset`.** Taffy puts the root it lays out at
  the origin, so an `Absolute` root ignored `left`/`top`/`right`/`bottom` and every dialog sat in
  the top-left corner. `left`/`top` (px or % of the window) or, when `Auto`, `right`/`bottom`
  from the far edge now place it; static roots are unchanged.
- **UI clipping: `gizmo::ui::ClipContent`.** A node carrying it cuts its own label and every
  descendant's background and label to its box (nested clippers intersect). Glyph quads are
  trimmed on the CPU together with their texture coordinates, so a cut letter is cut, not
  squashed, and it costs no draw call. `TextRenderer::queue_clipped` / `queue_rect_clipped` are
  the renderer half. `ui_layout`'s overflowing fourth button is now cut at its edge.
- **Colour tweens: `ColorTween`.** `ColorTween::to(colour, s)` and `fade_to(alpha, s)` ease the
  colour of an entity's `Sprite`, `Text` and `Material`, with `Tween`'s curves and repeats (the
  pass arithmetic is now one function, `Repeat::position`). Both draw paths advance it on the
  animation clock. `balon`, a 2D balloon-popping game, fades its popped balloons with it.
- **Particles work in `SimpleApp` games, and emitters can burst.** The simple scene switched the
  GPU particle system (and SSR, SSGI, GPU physics and fluid) off **every frame**, so
  `ParticleEmitter` did nothing in any `SimpleApp` game and a game could not turn SSR back on.
  The particle system now skips its dispatch and draw while nothing alive is in it
  (`GpuParticleSystem::is_idle`) and stays on; the other defaults are set once, before the game's
  setup. `ParticleEmitter::one_shot(n)`, `burst(n)` and `with_burst(n)` emit `n` at once; the
  emission rule is one function (`gizmo::systems::render::emit`) both draw paths call — the
  studio carried a copy of the loop.
- **Saving between runs: `gizmo::app::save::SaveData`.** A game's settings, scores and progress
  as typed key/values (`get::<T>`, `set`, `remove`, `save`), in `<data dir>/<game>/save.json` on
  the desktop and `localStorage` in the browser. Writes are atomic (temporary file + rename); a
  save that cannot be read is moved aside to `save.json.bad` instead of being overwritten. The
  menu demo remembers volume and fullscreen; `kristal_avcisi` remembers its best score.
- **A menu's three missing buttons** (`menu`, `docs/CAPABILITY_GAPS.md` §C15):
  - **Keyboard and gamepad navigation: `gizmo::ui::UiNavigation`.** A resource, off by default;
    on, the arrows / Tab / d-pad move a focus in reading order (wrapping), Enter / Space / the
    south button click the focused element via `Clicked`, the mouse takes the focus with it, and
    the focused element reads as `Interaction::Hovered`.
  - **Fullscreen at run time: `gizmo_core::window::WindowMode`** — borderless fullscreen or
    windowed, applied by the windowed app when the resource changes.
  - **Quitting: `gizmo_core::window::AppExit`.** Inserting it ends the windowed loop (through the
    same path as closing the window, now `shut_down`) and the headless loop, which before had no
    way out at all.
- **Tweens: `Tween` and `Ease`** (in `gizmo-animation`, re-exported as
  `gizmo::renderer::tween`, in the prelude). `Tween::to_position(p, 0.15).with_ease(Ease::OutCubic)`
  on an entity eases its `Transform` there — position, rotation (slerp) and scale, alone or
  combined, once, looping or ping-pong, eleven curves. It starts from wherever the entity is when
  it first runs, so a new tween replacing a running one does not jump. Both draw paths advance
  tweens on the animation clock before transform propagation (the render-parity driver list
  includes it). `kaydirmaca`, a sliding-tile puzzle, is the first user (§C14).
- **`poligon` — a first-person shooting range** (`docs/CAPABILITY_GAPS.md` §C13), and what it
  needed:
  - **Cursor grab and visibility: `gizmo::core::window::CursorOptions`.** A resource
    (`mouse_look()` = locked and hidden, `free()`) the windowed app applies to the window when it
    changes; `Locked` falls back to `Confined` where the platform cannot lock. Before, nothing in
    the engine could hold or hide the cursor.
  - **`gizmo::physics::apply_impulse(world, id, impulse, point)`** — push an ECS body at a point
    (linear and angular, waking it), with the id a raycast hit names. Before, a game borrowed the
    three components and reached into `Integrator`, which the facade does not export.
- **`kale` — a tower defence on `gizmo-ai`, `gizmo-ui` and the mouse** (`docs/CAPABILITY_GAPS.md`
  §C12), and what it needed:
  - **`gizmo::pointer::cursor_ray` / `cursor_on_plane`** — the world under the mouse, through the
    camera under the cursor (split screen included), and **`Ray::intersect_plane`**.
  - **Agents replan when the grid changes.** `NavGrid` keeps a revision that its obstacle
    methods and a rebuild bump (`mark_changed` for direct writes to `obstacles`); the navigation
    system replans every agent on the frame it changes, instead of at the next 0.5 s
    recalculation — until then they walked through the tower just placed.
  - **`gizmo::ui::pointer_over_ui(world)`** — whether the cursor is over any UI node, so a click
    on a panel is not also a click on the world (the game's first version placed towers through
    its own button bar).
- **Optional components in queries: `Option<&T>` and `Option<Mut<T>>`.** Every entity the rest
  of the query matches, `Some` where `T` is present. The access is declared regardless (an
  optional writer serialises like a writer; `(Mut<T>, Option<&T>)` is the aliasing panic); sparse
  storage is tested per row and refuses chunk iteration. Tested for table and sparse presence,
  change marking, aliasing and the declared write; Miri-clean under the CI flags.
- **UI clicks: `gizmo_ui::Clicked`, in `ButtonBundle`.** `true` for exactly the frame the primary
  button is released over the element it was pressed on; released off it, the click is cancelled.
  `Interaction` is a per-frame state and every game had to diff two frames to see a click. The
  interaction system updates it through `Option<Mut<Clicked>>`, so a node without one works as
  before. `ui_layout` counts clicks on its buttons. **`ButtonBundle` gained a field** — a literal
  without `..Default::default()` needs `clicked: Clicked::default()`.
- **Moving platforms carry the character standing on them.** `character_controller_system`
  moves each grounded character by its floor's `Velocity` at the contact point (`v + ω × r`)
  before the step, so a sideways platform takes its passenger along and a turntable carries one
  round. Tested sideways, turning and up/down (the vertical case was already right through the
  ground snap and is pinned so the carry cannot double it); removing the carry fails the first
  two.
- **Tuples are system parameters.** `fn f((time, state): (Res<Time>, Res<State<S>>))` — two to
  eight members, nesting freely — the anonymous form of `system_param!` and the way past the
  nine-parameter limit. Members' states are kept per member (a `Local` in a tuple keeps its value)
  and their access declarations are forwarded one by one; a test compares a nested tuple's
  declaration with the flat list's, and dropping the forwarding fails it.
- **Sound without sound files: `gizmo_audio::synth`.** `wav_from_samples(samples, rate)` encodes
  mono PCM as a 16-bit WAV (clamped, non-finite as silence); `AudioManager::load_samples` registers
  generated PCM; `Blip::new(wave, hz, seconds).with_slide(end_hz).with_volume(v)` renders a short
  effect — sine, square, triangle, saw or seeded noise, an exponential pitch slide, an attack and a
  linear decay to silence, so it neither starts nor ends on a click — and `.wav()` hands it to
  `load_sound_bytes`. It plays through the same decoder as a file. Tested by decoding the encoder's
  output with rodio sample for sample, and on length, peak, clicks, the slide's pitch ratio and
  noise reproducibility; five mutations (no slide, no decay, stuck noise, no clamp, wrong rate in
  the header) each fail a test. `kristal_avcisi` makes its four effects this way.
- **`kristal_avcisi` — a complete 3D game.** Top-down arena, emissive additive crystals, chasing
  hunters, lives, a clock, Menu → Playing → Over on `add_state` / `on_enter` / `DespawnOnExit`,
  gameplay as one `.chain()`, rect lights, hand-set fog, a camera clear colour. What it ran into
  is in its header and in `docs/CAPABILITY_GAPS.md` §C10; the two above came out of it.

- **Object motion blur.** `PostProcess::motion_blur` now blurs moving objects too, not only camera
  motion: the composite reads the G-buffer's velocity (group 4 on native, `VelocityBinding`) for
  geometry, with a neighbour-max search so a moving object's trail reaches the background it just
  uncovered; the sky keeps the camera's reprojection. Under a still camera a cube moved 0.3 m loses
  72 % of its edge energy while a still cube's pixels do not change. Transparent objects are not in
  the G-buffer and blur with what is behind them.

- **Per-object velocity in the G-buffer: `gizmo_renderer::motion`, `Renderer::motion_history`,
  `DeferredState::velocity_view`.** Each entity's previous model matrix is kept and uploaded beside
  the instance buffer; the G-buffer pass writes RT4 `velocity` (`Rg16Float`, screen-UV motion, object
  and camera together; exactly zero for a still object under a still camera). The G-buffer is now 36
  bytes per sample, so native devices request `max_color_attachment_bytes_per_sample` up to 64.
  Groundwork for object motion blur; nothing reads the target yet.

- **`EventMutator<T>`** — a system parameter that changes the readable events in place (a damage
  clamp, a tag) before the readers ordered after it see them; `Events::iter_mut` underneath. In
  the prelude.

- **`Query::entity(id)`** — the generation-checked `Entity` for an id a query yielded, so a
  scheduled system (which never has `&World`) can hand a real handle to `Commands` instead of
  forging `Entity::new(id, 0)`, which is wrong for every recycled id.

- **`World::get::<T>(entity)`** — one entity's component without building a query, from either
  storage. Checks the entity's generation, so a stale handle reads `None` rather than whatever
  entity now has its id. Read-only; writes still go through `query_mut`, which marks changes.

- **Systems may return `Result`.** A system function returning `Result<(), E>` (`E: Display`)
  can use `?`; an `Err` goes to the world's `SystemErrorHandler` resource (a `fn(system, error)`),
  or by default to a `tracing::error!` naming the system, and the system runs again next frame.
  `SystemOutput` is the trait behind it; `()` systems are unchanged.

- **Irradiance volumes you place: `gizmo_renderer::irradiance::IrradianceVolume`.** A component
  with a box, a resolution and an ambient; both render paths bake it from the scene's directional
  and point lights and upload it (`systems::render::sync_irradiance_volume`), and rebake only when
  the volume or a light changes. Saved in scenes. `IrradianceState` gained `baked_from`.

- **Deband dither: `Renderer::deband_dither`.** Half an 8-bit step of noise before the output,
  against banding in dark gradients. Off by default. `PostProcessUniforms::_tonemap_pad` became
  `deband_dither` + a one-word pad.

- **Two more tone-mapping curves: `TonemapCurve::AgX` and `TonemapCurve::PbrNeutral`.** AgX
  (log encode, sigmoid, inset/outset — highlights roll toward white rather than skewing hue) and
  Khronos PBR Neutral (identity below 0.76, so base colours read as authored; a shoulder above).
  ACES stays the default; the enum's existing values are unchanged.

- **Shadow bias multipliers: `ShadowSettings::with_bias(depth, normal)`** (`depth_bias`,
  `normal_offset`, both 1 by default — the previous bias exactly). They scale each path's own
  calibrated depth bias and the cascade normal offset; `SceneUniforms` gained `shadow_bias` at its
  tail (fixed part 608 B) and `ShadowFrame` gained `bias_scale`.

- **Hand-set fog: `Renderer::fog`** (`Fog::new(color, density).with_height(falloff, base)`). Replaces
  the environment preset's height fog outright, so fog can be set without taking a preset's whole
  look. `SceneUniforms` gained `fog` and `fog_shape` at its tail (fixed part 560 → 592 B; the light
  ceiling is 1014), `EnvironmentFrame` gained `fog`. Fixed on the way: a fog with zero height
  falloff divided by zero and vanished.

- **Wireframe colour: `WireframeConfig::color`.** One colour for every wireframe line, readable
  on any material (the lit lines nearly vanished on a pale one). Native only. `WireframeConfig`
  gained the field (a struct literal needs it; it is no longer `Eq`), `SceneUniforms`'
  `_pre_align_pad` became `wireframe_color` + a one-word pad, and `EnvironmentFrame` gained
  `wireframe_color`.

- **Gated observers: `World::add_observer_if(condition, system)`.** A lifecycle observer that runs
  only while a `run_if`-shaped condition holds (`in_state(..)` works as is). The plain
  `add_observer` closure is never shown the world, so it could not gate itself.

- **Background colour: `Camera::clear_color`** (`with_clear_color`, an inspector colour). Fills
  the frame where nothing is drawn — the deferred pass's empty pixels, the forward-only
  pipeline's clear, the editor's game view — per camera. `None` keeps each path's own.
  `SceneUniforms::_align_pad` became `clear_color` (same size and offset);
  `EnvironmentFrame` gained `clear_color`.

- **SSAO radius and bias: `SsaoState::set_shape(queue, radius, bias)`.** The sampling radius
  (0.5 m) and depth bias (0.015) were literals in `ssao.wgsl`; they ride the kernel uniform now,
  with the old values as `SSAO_DEFAULT_RADIUS` / `SSAO_DEFAULT_BIAS`.

- **Surfaces can refuse shadows: `MeshRenderer::receives_shadows`** (`with_receives_shadows`,
  and an inspector checkbox). `false` keeps the sun's cascades, contact shadows and the
  point-light cube off that surface, in the deferred, forward and baked-lit paths; it rides the
  instance's `emissive.w` (`InstanceRaw::with_shadow_receiving`) into the G-buffer's RT5 alpha.
  Scenes saved before it load as receiving.

- **Shadow reach: `Renderer::shadow_settings`** (`ShadowSettings::{distance, lambda}`, with
  `with_distance` / `with_lambda`). How far the sun's cascades reach (100 m by default) and how the
  four split it (λ 0.75) were constants; both paths read the setting now.
  `csm::compute_directional_cascades_with` is the parameterised form, and `SceneSetupInputs`
  gained `shadow_settings`.

- **The game path publishes `RenderStats`** (draw calls, instances, triangles, sampled GPU
  memory), counted as the editor counts them, so a game can read its own draw-call count; the
  `many_cubes` demo shows it. Under split screen it holds the last view drawn.

- **An inert `DespawnAfter` is reported.** With a `DespawnAfter` or `DespawnBelowY` attached and no
  `LifetimePlugin` installed, `default_render_pass` logs one warning per world
  (`lifetime::warn_if_inert`); the plugin inserts `LifetimeActive`, which silences it. A custom
  loop running `LifetimeSystem` itself should insert the marker too.

- **System chains: `(a, b, c).chain()`.** `IntoSystemChain` (in the prelude) turns a tuple of 2–8
  systems, bare or configured, into a `SystemChain` that runs them in the listed order: each gets a
  generated label and an `after` on the one before. `Schedule::add_chain`,
  `App::add_update_chain` / `add_system_chain`, `SystemChain::in_phase`. The `schedule_internals`
  demo's chain mode uses it (one ordering in 650 frames).

- **Driven state machines: `App::add_state`, `App::on_enter`, `App::on_exit`, `DespawnOnExit`.**
  `add_state(initial)` makes `State<S>` a machine the app loop drives: once a frame, before the
  fixed and update schedules, a queued `State::set` is applied and the hooks run (`on_exit` of the
  old state, its `DespawnOnExit` entities despawned with their children, `on_enter` of the new).
  Hooks get `&mut World`. **The initial state's `on_enter` runs on the first frame** — a bare
  `State` never reports it. Also as free functions in `gizmo_core::state` (`add_state`, `on_enter`,
  `on_exit`, `run_state_drivers`) for custom loops. The `states` demo now uses it, without the
  render-closure request resource it needed before.

- **Bloom reach: `Renderer::bloom_radius` and `Renderer::bloom_iterations`.** The radius spreads
  the blur's taps (1 = the previous blur, clamped to 0..=16); the iterations run the separable
  blur again (1–8). Defaults are bit-for-bit the old steps. Native only, as bloom is.
  `gizmo_renderer::post_process::blur_steps` is the step arithmetic.

- **Blend modes: `BlendMode` and `Material::with_blend_mode`.** `Alpha` (the default and the
  previous behaviour), `Additive` (fire, sparks, glows), `Multiply` (tinted glass, stains — alpha
  is not consulted; fade toward white) and `Premultiplied`. Any mode but `Alpha` makes the
  material transparent. Honoured by the PBR and unlit routes in both draw paths through six new
  pipelines (`SceneState::blend_variant`), saved in `MaterialDesc::blend_mode`
  (`#[serde(default)]`), editable in the material inspector, and in the prelude. The
  `blend_modes` demo opens on the four side by side.

- **Light cookies: `SpotLight::cookie` / `with_cookie`, `Renderer::insert_light_cookie`,
  `gizmo_renderer::cookies`.** A spot projects an image through its cone (a window frame, leaves,
  a coloured gel): its colour multiplies the light's. Up to eight cookies resident at once, 256²
  each, in one texture array bound beside the shadow maps (shadow group, bindings 3 and 4). A
  cookie is a name registered from memory, or on native a path read from disk the first frame a
  spot names it (a missing file is logged once and the spot stays a plain cone). The image's up is
  world up as seen down the cone. Native only: the web forward pipeline has no shadow group. The
  `area_lights` demo projects a procedural window.

- **Rectangle lights: `RectLight`.** A one-sided panel (`width` × `height` in the entity's local XY,
  lighting along its forward axis, local −Z): diffuse is the exact cosine-weighted solid angle of the
  rectangle (Lambert's polygon formula), specular the representative point on it, renormalised
  across each extent. `intensity` is on-axis, so a small panel face on lights like a `PointLight`.
  Light type 3 in `LightData` (orientation quaternion in `direction`, half extents in `params.zw`);
  `compute_rect_lighting` in `common.wgsl`, both draw paths, and the volumetric pass keeps the air
  behind it dark. Saved in scenes, editable in the inspector, addable in the studio. Not a shadow
  caster. The `area_lights` demo now shows the sphere, tube and rectangle lights over a glossy floor.

- **Tube lights: `PointLight::source_length` (`with_source_length`).** A point light whose source is
  a capsule along the light's local +X: specular takes the representative point on the segment
  nearest the reflected ray (Karis 2013), the lobe is renormalised for the line as well as for the
  sphere, so a long fluorescent tube shows a long highlight without adding energy. Combines with
  `source_radius` (the capsule's radius). 0 (the default) is the previous light. The axis rides in
  `LightData::direction` and the length in `params.w`; `compute_tube_lighting` in `common.wgsl`, both
  draw paths.

- **Sphere lights: `PointLight::source_radius`, `SpotLight::source_radius` (`with_source_radius`).**
  A light's source as a sphere: specular uses the representative point on it nearest the reflected
  ray, renormalised so a bigger source spreads its energy rather than adding to it — a glossy
  surface shows a highlight the size of the bulb's reflection. 0 (the default) is the previous point
  source. Carried in `LightData::params.z` (previously unused); `compute_sphere_lighting` in
  `common.wgsl`, both draw paths.

- **FXAA quality presets: `FxaaQuality` and `FxaaState::set_quality`.** Low / Medium / High / Ultra,
  after the classic FXAA presets (contrast threshold, minimum threshold, search steps). `High` is
  the default and exactly the previous pass. `FxaaParams::_padding` is now `quality`.

- **Contact shadows: `DirectionalLight::contact_shadow_length` / `with_contact_shadows`.** A
  16-step screen-space march toward the sun in the deferred lighting pass, for what the shadow map
  misses: anything shorter than its depth bias or finer than its texels — a step, the line where an
  object meets the floor. 0 (the default) is off. Carried in `SceneUniforms::cluster_depth.z`
  (previously unused); `SunFrame` gained `contact_shadow_length`.

- **Soft sun shadows: `DirectionalLight::angular_radius` / `with_angular_radius`.** The sun's
  angular radius (radians) sets a physical PCSS penumbra, `2·d·tan θ` — sharp at contact, soft
  with distance from the caster. 0 (the default) keeps the previous near-crisp edge: the deferred
  path's PCSS had a constant light size and a filter clamped to about one texel, so it never
  softened anything. Carried in `SceneUniforms::camera_forward.w` (previously unused).
  `SunFrame` gained `angular_radius`: a struct literal needs it, or `..Default::default()`.

- **The studio captures reflection probes.** It calls the now-public
  `gizmo::systems::render::capture_reflection_probes` before its passes, so the editor viewport
  reflects what the game will. The game path's draw list skips `EditorOnly` entities, so editor
  furniture never reaches a probe (and never reached a game frame anyway).

- **Transparent surfaces reflect reflection probes (native).** The forward pass's specular
  environment was a hemispheric stand-in; it now reads the probes through `probe_environment`,
  moved into a shared shader module (`gizmo::reflection_probes`). The lit forward pipelines gained
  group 5 (the irradiance volume's group), bound once per forward pass in both the game path and the
  studio. Without probes the stand-in is returned unchanged.

- **Several reflection probes, blended: `ReflectionProbe::blend_distance`.** Up to four probes in
  one cube array. Boxed probes apply inside their boxes, fading in from the walls and normalised
  where they overlap; the first unboxed probe (else the sky) fills the rest. Probe parameters edited
  after a capture now reach the lighting pass without a recapture (they did not). A single boxed
  probe no longer reflects itself outside its box — the sky does. `IrradianceState::set_reflection`
  takes a `ReflectionSet`; binding 2 is a `texture_cube_array`.

- **The clear-coat layer reflects the reflection probe.** It read the procedural sky even with a
  probe in the scene; now it reads the probe at its own 0.08 roughness, through the parallax lookup.
  The probe's prefiltered rough mips are tested (saturation and the gap between opposite walls fall
  at the roughest mip).

- **Box-projected parallax for reflection probes: `ReflectionProbe::influence` /
  `with_influence(half_extents)`.** Reflected rays are traced to the probe's box (the room) before
  the cube lookup, so a mirror away from the probe reflects the part of the room it faces. Measured:
  a mirror 3 m off the probe goes from 1 008 magenta / 528 white (direction only) to 1 536 white.
  `IrradianceState::set_reflection` now takes a `ReflectionSource`.

- **Reflection probes: `ReflectionProbe` component, `gizmo_renderer::reflection`.** The scene
  captured from the probe's position into a prefiltered HDR cube (six 90° renders, GGX mips by
  roughness), read by the deferred lighting pass's specular term in place of the procedural sky —
  a chrome sphere in a red room now reflects red. Captured on the first frame and after
  `request_capture()`. No probe: the sky, bit-identical. One probe at a time, by direction only (no
  parallax). `IrradianceState` gained bindings 2–4 and `set_reflection`. Demo: `pbr` with
  `GIZMO_PROBE=1`.

- **Camera motion blur: `PostProcess::motion_blur`.** A shutter fraction on the camera's grade
  (0 = off, the default; 0.5 = 180°). The composite pass reprojects each pixel with the last frame's
  unjittered view-projection (`Renderer::previous_view_proj`, per split-screen view) and averages
  the HDR frame along the motion, capped at 5 % of the screen. A still camera and the first frame
  are bit-identical to the shutter closed. Editor: a "Motion Blur" slider in the camera's grade.
  `PostProcessUniforms` grew to 160 bytes (`motion_blur`, `motion_blur_max`, `reproject`). Only the
  camera's motion: there is no per-object velocity.

- **Auto exposure: `renderer.auto_exposure` (`gizmo_renderer::auto_exposure`).** The luminance
  sensor (`LuminanceReduce`) fed back into tone mapping entirely on the GPU: one compute step moves
  the exposure toward `key / mean` in stops at a frame-rate-independent rate
  (`AutoExposureSettings { key, adapt_to_bright, adapt_to_dark, min_exposure, max_exposure }`), and
  the composite pass reads it as group 3 on top of `Camera::exposure`. Off by default — then group 3
  holds 1.0 and frames are bit-identical. Native only. Per split-screen view. Measured in
  `auto_exposure` (`GIZMO_AE_SENSOR=engine`): bright/dark station gap 131.0 → 35.8 at no measurable
  frame cost.

- **CAS sharpening: `renderer.cas` (`gizmo_renderer::cas::CasState`).** Contrast-adaptive
  sharpening as the last post pass — composite → FXAA → CAS → output — to give back the detail TAA
  and FXAA blur away. Off by default (it changes every frame's look); `cas.enabled = true` and
  `set_sharpness(queue, 0..=1)`. Flat areas are left exactly as they are; split-screen views and
  the HUD are handled like FXAA's. Measured in `anti_aliasing`: TAA + CAS mean gradient 2.60 →
  3.24, hardest step 145 → 184 (key 5 / `GIZMO_AA=taa_cas`). MSAA stays out by decision (deferred
  G-buffer; see CAPABILITY_GAPS §A6).

- **Split screen: `Camera::viewport` and `Camera::order`, drawn by `render_viewports`.** Give a
  camera a rectangle of the target (`Viewport::left_half()`, `quarter(i)`, `new(x, y, w, h)` — fractions,
  top-left origin) and `default_render_pass` draws every such camera into its own rectangle, lower
  `order` first (a picture-in-picture map is a small viewport with a higher order), then the HUD
  once over the whole target. Each view is projected at its rectangle's aspect, submitted on its own
  (the draw path's `queue.write_buffer` uploads — sprite vertices, culled instances, the grade —
  order against submission, and in one encoder the first view drew the last view's instance list:
  0 of its pixels right), and keeps its own TAA/SSGI history (`Renderer::with_view_history`).
  Animation, GPU physics, fluid and particles still advance once per frame. New renderer methods:
  `run_post_processing_in` (region + optional HUD) and `record_overlay`. Six mutations, each red.
  Demo: `split_screen`. `Camera` gained two fields (`#[serde(default)]`; struct literals need
  `viewport: None, order: 0`).

- **The character controller honours one-way platforms; `CharacterController::drop_through_timer`.**
  The kinematic `update_character` ignored `Collider::one_way`, so a character's upward sweep hit
  the underside and it could not jump through. It now applies the pipeline's own rule
  (`Collider::one_way_keeps`) at every ray, with two additions a capsule needs: only the **feet**
  are caught (the body's middle and head rays pass through, or a character sinking through would
  snag on its chest), and only feet that are on or above the top — a jump that leaves the feet
  inside the slab falls back instead of being snapped up by the ground ray, which starts `radius`
  above the feet. `drop_through_timer` (written by the game, counted down, `#[serde(skip)]`) makes
  one-way colliders ignored while positive: down + jump. Tests compare each run with a solid
  platform; four mutations of the rule (solid, no depth check, no drop, no feet-only) each break
  at least one. A side-on character on this controller stays at `z == 0.0`. Demo: `platformer`'s
  blue ledge, S + SPACE to drop.

- **One-way platforms: `Collider::one_way(up)` (field `Collider::one_way: Option<Vec3>`).** A
  collider that stops only bodies arriving from its `up` side (collider-local, turns with the
  body): jump up through it from below, land on it from above. The pipeline drops a pair's
  contacts unless the normal points out of the platform within 60° of `up` and the other body is
  not rising through it faster than 0.1 m/s — the rule is `Collider::one_way_keeps`, in one place.
  Pairs without a one-way collider pay nothing; `headless_stress_test`'s hash is unchanged.
  `#[serde(default)]`, so scenes saved before load as solid. Tests pair each run with a solid
  platform (which sends the ball back down) and an upside-down one (which blocks from below).

- **2D shapes: `Collider::polygon_2d`, `polyline_2d`, `circle_2d`, `rect_2d`.** Built from points
  in the XY plane and extruded `depth` along Z, for bodies locked with `RigidBody::planar_xy`: a
  convex polygon becomes a convex-hull prism (ramps, wedges, triangles), a polyline a static strip
  of quads (hilly ground). No solver change — the engine's 2D physics stays 3D shapes on the
  plane, so 2D and 3D bodies collide with each other. Tested end to end: a triangle settles on its
  base, a ball rolls down a polyline slope and stays on it (a strip with no area lets it fall
  through, which the test catches).

- **Text wrapping: `Text::max_width` / `with_max_width`, and `FontLibrary::layout_wrapped`.**
  Lines wider than the width break at spaces (the space is dropped); a word too wide on its own
  is cut between characters rather than overflowing. In glyph pixels in both spaces. `None`, the
  default, keeps the old behaviour of breaking only at `\n`. A `gizmo-ui` `Node` does not wrap its
  text on its own — `gizmo-ui` never measures text, so its box can be narrower than any word.
  Lines of a multi-line text can be aligned: `Text::align` / `with_align(TextAlign::Center)`
  (`Left` default, `Right`), backed by `TextLayout::align` and `TextLayout::line_widths`; the
  `text` demo shows a wrapped, centred paragraph.

- **`RigidBody::planar_xy()` — the 2-D setup in one call.** Locks Z translation and X/Y rotation,
  the three lines `kule_yikici` and `hill_climb` (twice) wrote by hand; all three use it now.

- **`gizmo::physics::tilemap_collider(&map, depth, solid)` — collision for a tile level.** The
  tiles `solid` accepts become one static compound collider in the map's own frame, with cells
  merged into as few boxes as the grid allows (row runs, then equal runs in consecutive rows): a
  flat ground of any size is one box, which also leaves no seams for a sliding body to catch on.
  Tested end to end — a ball dropped on a tile floor rests on its top edge.

- **`Tilemap` — a grid of tiles from one tileset image, as one component.** Built empty
  (`new`), from text rows with a legend (`from_rows`), or edited with `set` / `fill`; `get`,
  `tiles`, `cell_at` (the cell under a local point) and `cell_center`. Tile `(0, 0)` is the
  top-left and rows go down, from the entity's origin. Drawn through `record_sprites` on both
  draw paths, so a map sorts on its `layer` with world sprites and costs one draw call — a GPU
  test holds it pixel-identical to the same tiles drawn as sprites. `sprite_2d`'s ground is one
  `Tilemap` instead of 240 sprite entities. Only the cells the camera can see are queued
  (`visible_cells`, conservative — a view past the horizon gets the whole map): a 2000 × 2000 map
  queues 100 tiles in the GPU test and draws the same picture as a 40 × 40 patch. Collision:
  `tilemap_collider`.

- **`SpriteAnimation` — sprite-sheet animation as a component.** Plays cells `first..=last` of a
  `columns × rows` sheet at `fps`, looping or once (`once()`, `finished()`), forwards or
  backwards, pausable (`playing`). `set_run(first, last)` switches runs and restarts only on a
  change, so a game can pick the run from its state every frame. Both draw paths advance it with
  the clock's delta (`sprite_animation_system`, beside the skeletal animation drivers), so
  `set_time_scale` and pause apply; `render_parity` holds both paths to it. `sprite_2d`'s player
  uses it in place of its hand-computed frame.

- **`gizmo::physics::sprite_collider` / `sprite_collider_scaled` — a box collider derived from a
  world-space `Sprite`.** Size and anchor both carry over: a centred sprite gets a
  `Collider::box_collider`, any other anchor an `offset_box` placed where the renderer puts the
  quad. The scaled variant applies `Transform::scale`, which the renderer applies to a sprite and
  the physics does not apply to a collider. `None` for a screen sprite or one with no area.
  (Requires the `render` and `physics` features.)

- **`gizmo::simple::FixedPhysics` and `gizmo::simple::sync_transforms` — fixed-step physics for a
  game that owns its camera.** `simple_scene_update` steps physics but also flies the camera with
  WASD and the mouse, and slices the frame delta into ≤16 ms pieces, so how many steps run depends
  on the frame rate. A game that needed neither wrote its own accumulator (`kule_yikici` did).
  `FixedPhysics::new(hz)` steps at exactly `1/hz`, runs at most 8 steps per call (adjustable with
  `with_max_steps`) and drops the debt past that, and exposes `alpha()` and `reset()`.
  `sync_transforms` is the transform sync + propagate that `simple_scene_update` ends with. The
  game owns the driver, so it does not share the windowed runtime's `PhysicsTime`.

- **`ProjectionMode::OrthographicFit { width, height }` — an orthographic camera that fits the
  window.** Plain `Orthographic { height }` fixes only the vertical extent, so a portrait window
  cut the sides off a 2D playfield (measured in `kule_yikici`: 948×1028 showed ±7.4 units, the
  catapult at x = −11 was off screen). The new mode shows at least `width × height` in any window
  shape. Also `ProjectionMode::view_extent(aspect)` (what an orthographic view actually shows) and
  `ProjectionMode::is_orthographic()`. **Breaking for exhaustive matches** on `ProjectionMode`
  inside this workspace only — the enum is `#[non_exhaustive]`, so downstream code already has a
  wildcard arm.

- **Five vehicle setup knobs that were fixed constants.** Real car data gives each of these
  separately, and a downstream racing project had to approximate all five:
  `Wheel::suspension_rebound_damping` (was always 2.5 × bump; data can give rebound ≈ bump),
  `VehicleTuning::brake_bias_front` / `brake_bias_rear` (was 60 / 40),
  `VehicleTuning::anti_roll_front` / `anti_roll_rear` (one rate served both axles — the main
  under/oversteer balance knob), `Wheel::sliding_grip_floor` (the 0.35 a sliding tyre keeps of
  its other axis — now also `pacejka_combined_with_floor` and `DEFAULT_SLIDING_GRIP_FLOOR`), and
  `AeroPackage::downforce_speed_exponent` (downforce grew only with v²; `1.0` makes it linear).
  **Every default is the old behaviour bit for bit**, measured by an A/B probe — a car driven
  3600 steps through throttle, braking, steering and speed, its state hashed per step — run on
  the old and new code: `0f0f276ca1978a09` both times. The probe is sensitive: a 1e-7 change
  to any of three knobs changes the hash. That is why the brake bias is two fields and not
  `bias` and `1 − bias`: in `f32`, `1.0 − 0.6` is `0.39999998`, which alone changed the hash.
  New fields on `Wheel`, `VehicleTuning` and `AeroPackage`: a struct literal without
  `..Default::default()` needs them added.

- **`kule_yikici` — a small, complete game on the engine.** A catapult, a tower of crates on real
  rigid bodies kept to the XY plane by axis locks, five shots, win/lose, restart, a ballistic aim
  line and a HUD (sprites and text over the tone-mapped image). Every image is generated in code.
  What it had to build for itself — no 2D collision shapes, sprite and collider sized separately,
  no level-reset helper, no fixed-step driver for a game that owns its camera, and an orthographic
  camera that does not fit a portrait window — is in its header and `docs/CAPABILITY_GAPS.md` §C9.

- **A game's own components in the editor, end to end.** One call —
  `gizmo::register_editor_component::<T>(&mut world, "Name")`, i.e.
  `ComponentRegistry::register_editable` on the world's registry, for any
  `Component + Serialize + DeserializeOwned + Default` — and the in-engine editor shows the
  component with a section of its own, edits its fields, adds it from ➕ (as `T::default()`),
  removes it with 🗑, and writes it when it saves. Every link of that chain was broken before:
  - **Nothing applied the edits in the in-engine editor.** It drew the generic section, accepted
    the drag, queued `pending_json_updates` — and only `gizmo-studio` ever drained that queue.
    `gizmo_editor::component_requests` is now the drain both hosts share
    (`gizmo_app::editor_runtime::process_component_requests` runs it every frame).
  - **Integer fields could not be edited.** `draw_json_value` asked `as_f64` first, which every
    number answers, so a `u32` was shown as a float drag and written back as `4.0` — which
    `serde_json` refuses for an integer. Integers are now drawn and written as integers (unsigned
    stays non-negative); `null` (`Option::None`) is shown as absent instead of "unsupported type".
  - **➕ and 🗑 only knew names spelled out in a `match`.** The registry now carries a
    default-insert and a remove for editable types (`insert_default_fn` / `remove_fn`, kept in a
    private map so `TypeRegistration` — a public literal — gains no field), and both hosts fall
    back to them.
  - **An editor save left the component out of the file.** Every save, load, play snapshot and
    duplicate built `full_scene_registry()` from nothing. They now use
    `gizmo::scene_registry_for(world)` (= `scene_registry_for_world` in `gizmo-app`), the engine's
    registry plus the world's serializable registrations via the new
    `ComponentRegistry::extend_serializable_from` — which only adds, never overrides a built-in,
    and skips menu-only registrations (`gizmo-studio` lists `Material` that way, and each would
    have made every save warn once per entity). Play → Stop now restores game components too.
  `gizmo-studio` itself is a separate binary and cannot see a game's types; this is for the
  editor embedded in a game (`editor` feature) and for a studio build that registers them.

- **Sprites — the engine's first 2D path (`docs/CAPABILITY_GAPS.md` §A1).** A `Sprite` component
  (`gizmo_renderer::components`) draws a textured quad either in the entity's local XY plane,
  placed by its `GlobalTransform` (`SpriteSpace::World` — so it moves, rotates and scales with the
  entity, and a 2D game is an orthographic camera looking down `-Z`), or in window pixels
  (`SpriteSpace::Screen`, a HUD). Tint, sub-rectangle (`uv_rect`, `with_frame`/`set_frame` for a
  regular sprite sheet), `flip_x`/`flip_y`, a fractional anchor and an `i32` `layer`.
  Images load through `Renderer::load_sprite_image` / `_file` / `_rgba`, each with a
  `SpriteFilter` (`Linear`, or `Nearest` for pixel art); the decoder's error type does not leak.
  Order is layer, then — for world sprites — back to front by clip-space depth (a key that works
  under orthographic projection, where clip `w` is constant), then entity order; consecutive
  sprites sharing an image are one draw call. World sprites test the scene depth and write none.
  `IsHidden` hides a sprite exactly as it hides a mesh, ancestors included.
  Both hosts draw them through one shared pass, `gizmo::systems::render::record_sprites`, just
  before `record_text`. Corners are projected on the CPU with the **unjittered** view-projection,
  because the pass runs after TAA and the jittered matrix would make pixel art shimmer.
  Guarded by `sprites_reach_the_frame_in_place_in_order_and_behind_walls` (GPU): it fails with
  **890** px when the depth key is reversed and **784** px when the world pipeline's depth test is
  `Always`. Demo: `sprite_2d` — every image procedurally generated, nothing added to the repo.
  Not yet: mipmaps, atlas packing, 2D physics, a tilemap and a sprite-animation component.

- **The HUD is drawn after tone mapping.** Screen-space sprites, screen text and `gizmo-ui`
  backgrounds are now drawn onto the final image by a post-tonemap overlay
  (`gizmo-renderer`'s private `overlay` module), from inside `Renderer::run_post_processing` — the
  one function every output of both hosts goes through, FXAA path included — in the order
  backgrounds, sprites, glyphs. They used to go into the HDR target with the world, so a HUD was
  exposed, bloomed, tone-mapped and vignetted: an opaque `(0, 1, 0)` screen sprite read back as
  `(0, 219, 0)`, and now reads `(0, 255, 0)`. World sprites and labels stay in the HDR pass.
  Overlay pipelines are built per output format on first use; on a non-sRGB target the shader
  encodes to sRGB itself (linear 0.5 reads 188 on both `Rgba8UnormSrgb` and `Rgba8Unorm`, 128
  with the encode bypassed). `TextRenderer::begin_frame` now also forgets the upload counts and
  `record_text`'s early return calls it — otherwise the overlay, which draws from those counts,
  repainted a removed HUD forever (468 px measured). `TextRenderer::render` and
  `SpriteRenderer::render` draw world-space content only.
  The previous entry blamed tone mapping for the `sprite_2d` energy bar coming out mint; most of
  that was the colour: `Sprite::color` is linear, and `(0.35, 0.9, 0.45)` is sRGB
  `(160, 243, 179)`. The demo now uses saturated colours and says why.

- **`CommandQueue::clear`** — drops every pending command without running any, returning how many
  went. The teardown counterpart to `apply`, and what `World::clear_entities` now calls (see
  *Fixed*). A caller that wants the pending work to happen should `apply_commands()` *before* a
  clear, while the entities those commands name still exist.

- **One guarded hierarchy walk: `HierarchyExt::descendants_inclusive`.** Returns every entity
  reachable from a root down the `Children` links — the root first, then breadth-first —
  **cycle-safe and duplicate-free**. It exists because the same child-list descent was being
  hand-written at every call site that needed it, and a sweep found **six** unguarded copies (see
  *Fixed*, below — a seventh site is in that entry too, but it is a *mirror* into another
  library's tree rather than a copy of this descent, and only three of the six could be replaced
  by a shared walker at all). Having one guarded walker is still the point: the next person to
  need this should not have to remember the guard. Ids are returned rather than `Entity` handles
  and are not checked for liveness — a `Children` list may name a despawned id, so resolve with
  `World::entity` and expect `None`.

- **Untargeted events: `World::observe_global` / `trigger_global`.**
  The third door. `add_observer` is keyed to a component type and `observe` to a target entity; an
  event that belongs to neither — "the level loaded", "the round ended", "the save finished" — had
  no synchronous route at all and had to be an `Events<T>` queue read by a system a frame later.

  Dispatch is synchronous and in registration order: the listeners run inside the `trigger_global`
  call and can see and change the world before it returns. `Events<T>` is still the right choice
  when the reaction wants to be a *scheduled system* — batched, parallelisable, able to declare its
  access — and the documentation says which to reach for rather than leaving it implied.

  **The event needs no `Clone`.** The entity path requires it because a bubbling walk hands the
  same value to several entities; there is no walk here, so the listener takes the event by
  reference and an event carrying a `String` or a `Vec` costs nothing to publish.

  Re-entrancy follows the rule the rest of the module already had: the listener list is owned by
  the dispatch for its duration, so republishing the **same** type from inside terminates while a
  **different** type runs nested. A listener registered from inside a dispatch is appended after
  the ones already there and runs from the next publish — the merge-back is load-bearing and a
  mutation that overwrote instead of appending is caught by
  `a_listener_registered_during_a_dispatch_is_kept`.

  `observers` demonstrates it with two **independent** subscribers that do not know about each
  other, and a publisher that knows about neither: one records the result for the HUD, one logs.
  The cascade announces `ChainSettled` when it stops — measured at "26 mines · 8 rings" through the
  queue and "26 mines · 1 ring" when the listener drives it. Changing the mode changes when the
  announcement happens, not the announcement.

  Still open in that area: an observer cannot be gated by a run condition.

- **A listener can end a propagating walk: `World::stop_propagation()`.**
  Call it from inside a `World::observe` listener and the walk stops once that listener returns,
  instead of continuing up the `Parent` chain.

  **The gap had already diagnosed itself, and the fix is that diagnosis taken literally.** The
  entry read: *"what is missing is not access but a return channel — `On` arrives by value and the
  listener returns `()`, so the dispatch loop has nowhere to read an answer."* Handing the listener
  a `&mut World` earlier the same day **is** that channel. `stop_propagation` sets a flag on the
  world and `trigger` reads it after each listener returns, so the listener's return type never had
  to change — which also means the `observe` signature changed once this week rather than twice.

  Measured on the same five-link chain the gap entry was written from. Bubbling from the leaf
  visits `[4, 3, 2, 1, 0]`, and with a listener at link 2 *trying* to veto, **2** more links are
  still visited — that was the number in the entry. With the veto able to land, the same event
  visits `[4, 3, 2]` and **0** more. `observer_propagation` keeps both on `V`, because the size of
  a closed gap is only visible as a comparison.

  Two decisions the tests pin rather than leave to reading:

  - the vetoing entity's **other listeners still run** — the flag is read once that entity is
    finished, not between its listeners;
  - `trigger` **saves and restores** the flag around its own walk, so a nested dispatch that
    cancels itself cannot truncate the walk that called it. Both halves of that save/restore are
    load-bearing, and a different test catches each: dropping the reset-on-entry breaks
    `stopping_outside_a_dispatch_is_inert`, dropping the restore-on-exit breaks
    `a_nested_walk_does_not_cancel_the_outer_one`.

  Still missing from that row, and it stays open: the walk's *path* is always the `Parent` chain.

- **An entity-event listener is handed the world, so a chain reaction resolves in one frame.**
  `World::observe`'s listener now takes `(&mut World, On<E>)` — the same world the dispatch is
  running inside — so it can spawn, despawn, write components and call `trigger` again. Until now
  it received the `On` and nothing else, and anything a notification wanted to *do* had to be
  written to captured state and picked up by a later system.

  **The gap this closes was half wrong when it was written.** It read "callbacks get no world",
  naming observers *and* hooks. The hook types have taken a `&mut World` all along — `AddHook`,
  `SetHook`, `RemoveHook`, `DespawnHook`, and `ReplaceHook` was born with one earlier the same
  day — and a lifecycle observer's `On` is built by one of them, so `register_on_add` and its
  siblings were always the layer underneath. `observe` was the one route with nothing under it.

  **Measured, both ways, on the same chain.** `observers` drops a mine field of 70 and detonates
  the centre. Through the captured queue it reaches 26 mines in **8 frames**, one ring per frame.
  With the listener driving it — `trigger` called from inside the dispatch — it reaches **the same
  26 mines with the same 26 bubbled events in 1 frame**. The demo keeps both, on `M`, because
  watching the chain propagate is half of what it is for; it is now a choice rather than a
  constraint.

  One number moved while measuring, and it is worth keeping. The immediate path first reported
  **73** bubbled events instead of 26: it collects its neighbour list as a snapshot, and by the
  time it triggers the third entry the cascade from the first has already reached it. An event
  bubbles to its ancestors even when the target's own listener returns early, so the redundant
  triggers were not free. Re-checking before triggering brought it to 26 — the queued path had
  been doing that de-duplication in its drain all along.

  **Re-entrancy terminates structurally, not by a check.** The notified entity's listeners are
  owned by the dispatch for the length of the call, so an event sent back at its own target finds
  nothing to run, while another entity's listeners are live and run nested. That is the same shape
  component hooks already had. Five tests cover it, including that a listener survives the dispatch
  that detached it — the detachment lasts one dispatch, it is not a de-registration.

  `EntityListener<E>` names the boxed closure type, because three places have to spell it and a
  mismatch there means a `downcast_mut` that quietly returns `None`: a listener that is never
  called, with no error anywhere.

- **Lifecycle observers cover a component's whole life: `Insert`, `Replace`, `Remove`.**
  `World::add_observer` is generic over the marker, and the marker comes from the closure's own
  signature — `world.add_observer(|e: On<Remove, Hp>| …)` — so the ordinary call needs no turbofish
  and the phase is readable at the registration rather than inferred from the function name. Until
  now it built an `Insert` and nothing else; `Remove` and `Replace` were markers whose own
  documentation said "no dispatch path yet", and detachment was reachable only through a raw
  `RemoveHook`.

  The three **partition** a component's life. A write fires `Insert` **xor** `Replace` — never both,
  never neither — and a detachment fires `Remove`.

  `Replace` needed a fourth hook list rather than a reuse of `on_set`. `on_set` fires on the first
  write as well as every later one, and a hook is handed the entity and nothing else, so it cannot
  tell the two apart; subtracting the inserts means every caller keeping a per-entity ledger. The
  dispatcher already knows which branch it took — it is the only thing that does — so it says so
  once. `register_on_replace` is the raw hatch, and the sealed `Lifecycle` trait is what lets one
  closure's argument type pick a list.

  **Closing the gap turned an internal quirk into a broken promise, so that was fixed too.**
  `remove_bundle` fired `on_remove` for a bundle's sparse components and let its Table components
  out through `move_entity_to` in silence: the same component, removed two ways, answered
  differently. Nobody had to care while `Remove` was unreachable; `On<Remove, T>` makes it a
  contract. The bundle's Table members are now notified after the migration, which is where
  `remove_component` notifies for the same storage, and only for members the entity actually held.

  `removal_detection` had **measured** that silence and recorded it in its header as a fact — five
  removal paths, four hook calls. It now grows a `GIZMO_REMOVAL_SELFTEST=1` mode that prints the
  table instead of leaving it to be read off a HUD, and the re-measurement is five paths, **five**
  hook calls. `observers` drops its raw removal hook for the observer, counts all three phases, and
  ties `Replace` to something checkable: a mine is overwritten when it explodes, so the replace
  count must track the explosion count.

  Nine tests, and the two load-bearing ones were mutation-checked. Wiring `Remove` to the
  `on_add` list turned `remove_reaches_an_observer_by_both_routes` green **for the wrong reason** —
  the spawn filled the ledger and the end-state assertion could not tell that from a working remove
  path. It now asserts the ledger is empty before each detachment, and fails under that mutation.

- **Default query filters: an entity can be disabled instead of destroyed.**
  `World::default_query_filters_mut().add::<Disabled>()` and an entity carrying `Disabled` is
  invisible to every query a system **declares as a parameter**. The marker is yours — the engine
  imposes none, because the mechanism takes any `Table`-stored type, several if you like. The hatch
  is a query operand: `Query<(&Hp, With<Disabled>, IgnoreDefaultFilters)>` is how the system that
  re-enables entities is written, and it is in the signature rather than in a comment.

  **The gap's pricing was wrong twice, in opposite directions, and the second one nearly shipped.**

  It predicted "seven entry points in `query/`, each needing an opt-out". There are seventeen public
  `Query` methods and they all read one archetype list, so the filter is one predicate applied at
  construction: nothing per row, `has_row_filter` untouched — which is why chunk iteration still
  serves a filtered query — and `entity_count`/`len` become exact rather than over-counts. That
  shape is only available because a filter type must be `Table`-stored; `add` panics on a sparse
  one rather than filtering nothing silently.

  But it missed the only hard question — *which constructor* — and the first answer was **wrong**.
  Filtering `World::query_unchecked` looked like "the system path", because the parameter impl goes
  through it. It is also the engine's mutable-from-shared hatch: **98 call sites in 37 files, nine
  of them editor panels and seven of those the inspector** — egui draw functions taking `&World`,
  with no system near them. An adversarial review traced four consequences in the code before it shipped:

  - the **editor inspector went blank** for a disabled entity, and the scene-view manipulator with
    it, leaving no UI to re-enable it from;
  - **transform propagation froze whole subtrees**: its BFS enqueues children inside the `if let`
    that fetches the parent's `GlobalTransform`, so one disabled node stranded every *enabled*
    descendant in stale world space;
  - `sync_bodies` **destroyed** a disabled rigid body rather than pausing it — a body absent from
    the incoming list is removed, which permutes the component arrays, leaves joints dangling and
    invalidates earlier rollback snapshots. "Disabled" is supposed to mean the data is kept;
  - netcode rollback captured **unfiltered** and restored **filtered**, which is a desync.

  So the boundary is the parameter itself: `SystemParam for Query`'s fetch, one function. It covers
  the **44** demo files and **3** engine files that declare a `Query` parameter — game code writes
  systems, the engine reads the world directly.

  **Named limitation, because it is the price of that boundary.** Disabling hides an entity from
  *your systems' queries*. It does not pause the engine: physics still simulates it, transform
  propagation still updates it, audio still plays it, rollback still captures it. The four
  consequences above are why they must keep reading the whole world. The marker is a **view**, not
  a **state**.

  `nothing_but_a_system_parameter_is_filtered` asserts every constructor, `unsafe` ones included,
  and goes red if the rejected boundary comes back. Review also found `Or` silently swallowing the
  opt-out — it forwards `check_aliasing` and `has_row_filter` explicitly and had not been given the
  third, so `Or<IgnoreDefaultFilters, _>` compiled, read as an escape hatch and was filtered anyway.
  Fixed, with a test.

  `entity_disabling`'s old measurement — two systems, one remembering `Without<Disabled>` and one
  forgetting, diverging by 543 extra updates by frame 240 — is now an engine test asserting the
  divergence is zero over the same 240 frames, because the forgetful system can no longer be
  written. The demo's own replacement counter was rejected too and rewritten: it compared a
  filtered query against a filtered query, so it would have read zero even if the filter did
  nothing.

- **`Local<T>`: per-system state that the scheduler cannot see.** Until now a counter, a "did I
  already do this", a scratch buffer — anything a system wanted to keep between runs — had to be a
  world resource. That made it visible to every other system, and worse, visible to the *batcher*:
  two systems each keeping their own tally in a `ResMut<T>` declare a write of the same type, so
  they are kept apart and never run in parallel.

  `Local<T>` declares nothing at all. Measured: two systems holding a `Local<u32>` land in **1**
  batch, and the same two written with a resource land in **2** — the test asserts both halves,
  because the resource form is what the comparison is against.

  **It cost what `docs/CAPABILITY_GAPS.md` priced it at, and that is why it is its own commit.**
  `SystemParam::fetch` was a *static* function handed no per-system identity, so there was nowhere
  for a value to live and `Local` could not be added as another impl the way `Option<P>` was. The
  trait grew a `type State`, `fetch` a third argument, and the change reached nine impls, the
  `system_param!` macro, the 1..12 `IntoSystem` macros, the 1..6 `IntoCondition` macros and four
  call sites outside `gizmo-core`.

  Details worth knowing before meeting them:

  - **Per *built* system, not per function.** Registering the same function twice gives two
    independent values, which is also the answer to "why did my counter reset".
  - **Composites can hold one.** `system_param!`'s `State` is the tuple of its fields', so a
    `Local` inside a composite keeps its own value. Had that line been left as `()` the composite
    would have compiled and its counter would have reset every frame.
  - **Conditions can hold one.** A condition's state lives in the closure `into_condition` builds,
    so it is per condition — the same rule `distributive_run_if` already documents.
  - **`fetch_stateless`** is the provided method a caller with no state to hand over uses: `fetch`
    takes `&'w mut Self::State` because `Local` hands that reference to the system body, and a
    temporary `&mut ()` does not live long enough. It costs nothing — `()` is zero-sized.
  - One API consequence: a **`pub`** composite now needs its field types at least as public as
    itself, because `State` names them. Private composites — most of them — never meet it.

  `ecs_guide`'s header said "there is no per-system local state" and hand-rolled a `RoundLog`
  resource for its round counter. Both are gone.

- **The editor viewport ignored `alpha_cutoff` — the workspace's one standing red, closed.**
  `render_parity`'s capability inventory had reported `alpha_cutoff` as game-path-only since
  `05fcbff7` on 2026-08-22, and that assertion had been failing ever since: a gate left red is a
  gate that covers less every time it is ignored.

  It was a real defect, not a scanner artefact. The editor built its instances without the
  threshold and chose its bucket from `is_transparent` alone, so a pierced fence was solid in the
  viewport and pierced in the game. Measured before the fix at **11 654 of 16 384** pixels that
  every texel's alpha said should have been discarded. The test is binary by construction — a white
  texture and albedo alpha 0.3 against a 0.5 cutoff put *everything* under the threshold, so the
  correct frame is empty and "it faded a bit less" cannot pass.

  Two changes. The threshold now rides on the editor's instances (`ambient.w`, which `shader.wgsl`
  already discards on). And `draws_blended` is `pub`, shared by both loops, for the reason
  `gizmo-renderer::routing` exists: which bucket a material draws in is a *decision*, and a
  cut-out's contract is that discarding keeps the draw in the **opaque** pass — reading
  `is_transparent` alone moved it into the sorted blended bucket the moment its alpha fell under
  the threshold it was supposed to be tested against.

  `cargo test --workspace --no-fail-fast` is **244 binaries, 2 470 tests, 0 failures** — the first
  fully green run since the red appeared. The other half of that old sentence stays open and is not
  the same problem: deferred `alpha_cutoff` still needs the z-prepass to gain a fragment stage,
  while the editor draws forward, where the threshold only had to reach the instance.

- **Extrusion, and the sweep around an axis: one machine for fifteen shapes.** `3d_shapes` counted a
  26-mesh catalogue against the engine's six ready-made builders and found that **15 of the 20
  missing ones were one absent capability** — eight extrusions and seven ring extrusions. A prism, a
  pentagonal prism, a rounded slab and a torus of square section are not four features; they are
  four *outlines* handed to one machine.

  `AssetManager::create_extrusion(outline, depth)` takes a closed 2-D outline along Z (two caps, one
  quad per edge); `create_sweep(profile, radius, segments)` carries the same outline around the Y
  axis. Outlines are in `asset::primitives::extrude::outline` — `circle`, `ellipse`, `rectangle`,
  `stadium`, `star` — and `circle(r, 5)` *is* the pentagon, because a segment count is the only
  thing that separates them and two names for it would drift.

  **The caps are the half with a decision in them.** A triangle fan — the obvious answer, and what
  this demo's own hand-rolled pentagon used — is correct only for a *convex* outline; a star, an L
  or an arrow fanned from one vertex puts triangles outside the shape. `triangulate` is ear
  clipping, so a concave outline comes out right, and it is tested by **area** rather than triangle
  count: a wrong triangulation still returns `n − 2` triangles, and only the shoelace sum notices
  they do not cover the outline. A self-intersecting outline is refused rather than approximated,
  and the refusing loop is bounded — an ear clipper with no ear available otherwise spins forever
  inside a mesh builder.

  Winding is normalised rather than demanded: a clockwise outline extrudes to the same solid, which
  the existing `winding_tests` harness now checks for every generated shape in both directions —
  the extruder's winding is *derived* (from the outline, through the triangulation, reversed once
  for the back cap), so there are three places to get a sign wrong and each produces a solid that
  looks fine from one side.

  Not done: holes (an annulus is a sweep here, not an extrusion), bevels, smooth normals, and the
  five shapes that were never part of this gap — tetrahedron, conical frustum, icosphere, 3D
  segment, polyline. `3d_shapes` keeps hand-building the first two and says why.

- **Hiding is inherited — and the entry that asked for it had the facts backwards.**
  `docs/CAPABILITY_GAPS.md` listed a missing `Visibility` component whose consequence was *"hiding
  means `ShadowCasting::Only`, which still casts a shadow"*, and `infinite_grid` said the same and
  built its P key on it. Both were false, and already four days stale when the demo was written:
  `IsHidden` reached the game path on 2026-08-19 and it is a **full** hide — the entity is dropped
  before it becomes a draw item, so it is neither drawn nor cast. Measured now rather than argued:
  an `IsHidden` cube gives a frame **0 pixels** different from having no cube in the world at all,
  while `ShadowCasting::Only` leaves its shadow behind, which is what that variant is *for*.

  What was actually missing is the part nobody had written down. Both draw loops asked
  `hidden.contains(entity)` per entity, so hiding a parent left its children on screen — **1 886 of
  a parent/child pair's 2 946** pixels survived. `gizmo::systems::render::collect_hidden` walks
  `Children` down from every marked entity, both paths share it (two answers to "is this drawn" is
  what the 2026-08-19 fix was about), and it is `O(hidden subtree)`: a frame with nothing hidden
  visits nothing. A hierarchy cycle terminates rather than hanging the pass, which the unit tests
  build by hand because `add_child` should make one impossible.

  `infinite_grid`'s P key hides with `IsHidden` now, and its header says what the old one got
  wrong instead of quietly dropping it.

- **Run conditions combine: `or`, `and`, `not` — and the typed path could not be called at all.**
  Repeated `run_if` already ANDs (each call wraps the previous), but an OR had to be written inside
  one `run_if(|world| …)` closure, and that form is opaque: the scheduler cannot see what the
  predicate touches, so it marks the system **exclusive** and runs it alone in its batch. That was
  the cost, and it is now measured rather than asserted — a typed `or` and an unrelated system land
  in **1** batch; the same condition as a closure gives **2**.

  The combinators are typed, so the combined access reaches the scheduler from both sides: a system
  guarded by `or(reads Score, reads Paused)` is kept out of a batch with a writer of *either*. The
  union is declared even though `or` short-circuits — batches are decided before the step, so
  "might read" has to mean "reads".

  **Building them found that the typed path had never been usable.** `IntoCondition` was bounded
  only on `FnMut(P::Item<'_>) -> bool`, and `P::Item<'_>` is a projection the compiler cannot run
  backwards: given `|s: Res<Score>| …` it could not work out that `P1` is `Res<'static, Score>`, so
  every call was `E0283 type annotations needed` with no annotation a caller could write. The
  parallelisable half of run conditions existed, was documented as the way to keep a system out of
  its own batch, and could not be reached with anything taking a parameter. Fixed by the second
  `FnMut` bound that `IntoSystem` has carried all along.

  A consequence worth knowing before hitting it: a function that *returns* a condition must be
  written `-> impl IntoCondition<(Res<'static, T>,)>`, not `-> impl FnMut(Res<T>) -> bool`, or the
  second bound disappears behind the opaque type. Both `IntoCondition`'s docs and the
  `run_conditions` demo say so; the demo now drives two of its three cubes through the typed path
  and deliberately leaves the third on the closure form so the cost stays visible.

- **`gizmo-ui` draws.** The crate computed flexbox boxes and hover state from the day it was
  written and emitted nothing: its own docs said *"this crate emits no vertices and no draw calls"*
  and *"`BackgroundColor` is written and never read"*. Both were true, and both are now false.

  The bridge is small because both halves already spoke the same units — `Node` publishes absolute
  window-pixel rects and `TextSpace::Screen` takes them. `BackgroundColor` becomes a solid quad and
  a `Text` on the same entity is placed in that node's box, its own anchor choosing the corner
  (`Center` centres the label in the button; `TopLeft` puts it in the corner). The `Text`'s authored
  position is ignored when a `Node` is present, which is the only thing putting both on one entity
  can sensibly mean.

  **A background costs no pipeline.** The glyph atlas carries a fully-opaque patch, so a solid quad
  is a glyph quad whose coverage happens to be 1 — same shader, same instance buffer, one more
  instance. Quads are painted under every glyph in the frame whatever order they were queued in.

  Measured, with controls: a 60×30 node with a background changes **1 978/16 384** pixels (1 800 is
  the rectangle, the rest bloom) and the test fails with the quad not queued; a label authored at
  (100, 100) and given a box at (10, 10) changes **221** pixels inside the box and **0** outside —
  and drawing at the authored position instead is exactly what that 0 catches.

  The bridge lives in the facade and cannot live anywhere else: `gizmo-ui` sits *above* `gizmo-app`,
  so `gizmo-renderer` cannot see a `Node` and never will. `gizmo-studio` calls the same function, so
  the editor viewport shows the UI the game draws.

  `demo/src/bin/ui_layout.rs` is a taffy-laid row of buttons with labels and hover recolouring,
  including one deliberately narrow button whose label overflows — because there is still no
  clipping. Still missing and now named on the crate's own page rather than only in the repository:
  no z-order (the paint order is global — every background, then every glyph — so a label is always
  above every panel), no clipping, no click events, no keyboard focus, and one widget shape.
  `gizmo-ui`'s crates.io description said "there is no text rendering yet"; it does not now.

- **`Gizmos::depth_test` did nothing — the two pipelines it chose between were identical.**
  `GizmoRendererSystem` builds a "depth-tested" pipeline and a "no-depth" one, and both were
  `CompareFunction::Always`: the flag selected between two copies of the same state, and the
  field's own documentation — *"whether the lines are occluded by the scene"* — was false. Found
  while building the text overlay pass, which is the same pipeline pattern one slot earlier in the
  frame.

  **No picture the engine draws changes.** `Gizmos` derives `Default` (so `depth_test` is `false`)
  and `gizmo-studio` sets it to `false` explicitly, so the broken half was never selected — which
  is also why nothing caught it. What changes is that the flag now means what it says.
  `a_depth_tested_gizmo_is_hidden_by_geometry_and_an_untested_one_is_not` asserts the pair rather
  than either half: a line behind a wall leaks **115 of 16 384** pixels with the old state and
  **0** with the new, and the same line still draws when the flag is off — because "hidden" is
  something a line that is never drawn also satisfies.

- **The engine draws text.** Until now nothing drew a glyph except `egui`, a debug/editor UI layer
  — which is why every demo that wanted a label looked like a debug overlay. `docs/CAPABILITY_GAPS.md`
  §A2 was that gap and §E named it the first to close.

  `gizmo-renderer::text` is the font library, the glyph atlas and the layout; `Text` is the
  component, with two spaces (window pixels, or a camera-facing quad in the world), nine anchors, a
  colour and `\n`. **Both hosts draw it through one shared pass** — `gizmo-studio` calls
  `gizmo::systems::render::record_text` rather than keeping a copy, for the reason
  `render_parity.rs` exists.

  Measured, with the control in the same test: the same scene with and without text differs in
  **869/16 384** pixels and **0** with the pass not called; a string anchored at (8, 8) changes
  **869** pixels in the top-left quadrant and **0** in the bottom-right, which is the assertion a
  flipped y axis fails; a world label behind a wall changes **0**, and **1 589** with
  `CompareFunction::Always` in the world pipeline's place.

  **The tests build their own font.** The repository ships no typeface — that is a licensing
  decision belonging to the project rather than to a renderer — and a test reaching for a system
  font asserts against whichever face the machine happened to have. So `text::synthetic` emits a
  real TrueType file in memory: known em size, known ascent and descent, a known advance, one glyph
  that is a filled box of known side. Every number in the text tests is then a derivation rather
  than a measurement, and they run in CI and on wasm.

  **`ab_glyph`, sealed.** No `ab_glyph` type reaches a `pub` signature: the surface is `FontId`,
  `LineMetrics`, `PositionedGlyph`, `GlyphEntry` and `FontError`, all ours. It was **already in the
  lockfile** (winit's Wayland decorations pull it in through `sctk-adwaita`) and its whole tree is
  four small pure-Rust crates that build for wasm. Recorded in `docs/ENGINE.md` §4.

  **What it does not do, named rather than discovered later.** No default font — a `Text` whose face
  was never loaded draws nothing rather than substituting one. No wrapping, no shaping (so no Arabic
  joining, no Indic reordering, no ligatures), no bidi, no font fallback, no rich text; lines break
  on `\n` and nowhere else. Nothing is evicted from the atlas — it reports `is_full` instead of
  quietly dropping glyphs. Text is drawn into the HDR target before tone mapping, so it is exposed
  and bloomed with the frame: right for a world label, and the first thing to revisit when there is
  a post-tonemap pass to hang UI on. And **`gizmo-ui` is not connected to it yet** — `Node` still
  emits no vertices and `BackgroundColor` is still written and read by nothing. That is the next
  piece, and a smaller one: `Node` already publishes absolute window-pixel rects and
  `TextSpace::Screen` already takes them.

  `Renderer::load_font` / `load_font_file` are the entry points, and `demo/src/bin/text.rs` shows
  the lot: eight anchors on the window's edges, a size sweep, a multi-line note, and two world
  labels of which one sits behind a wall. It takes a face from `GIZMO_FONT`, falls back to a few
  system paths, and falls back again to the synthetic one — saying on screen that it did, because
  someone seeing boxes blames the engine first.

- **Water draws through its own pipeline, and the waves move.** `water.wgsl` was written,
  `water_pipeline` compiled every run and was stored in both `renderer.scene` and `Renderer`, and
  **no pass had ever bound any of it**. The cause was one line: `route(MaterialType::Water)`
  returned exactly `route(Pbr)`'s answer, so a water material was a PBR material with a different
  name. `Routing::is_water` now sends it forward — not for the reason the other forward types are
  forward, but because water displaces its own vertices, so a G-buffer filled by a shader that does
  not would record the flat plane's depth and normals while the visible surface is elsewhere. It
  joins `BatchKey` too: water and unlit both set `skips_deferred`, and an untextured plane of each
  shares the cached white-texture bind group, so without it the two keys are identical and one
  batch draws with the other's pipeline. Measured: the same surface as water and as PBR differs in
  **10 568 of 16 384** pixels, and **0** with the routing put back — the two frames were
  bit-identical.

  **Wiring it uncovered a second dead thing inside the first.** The shader read elapsed time from
  `scene.camera_pos.w`, a slot `frame_uniforms.rs` fills with a constant `1.0` and `gpu_types.rs`
  documents as unused; time is `cascade_params.z`. So even once bound, the ocean would have been
  frozen at t = 1.0 — entirely plausible in a still frame, and invisible to any single-frame test.
  Two seconds of elapsed time now move **3 730 of 16 384** pixels, and **0** with the old slot
  restored. `the_water_surface_is_drawn_by_its_own_pipeline_and_moves` renders three frames rather
  than two for exactly this reason.

  **And a third thing the route needed that the engine did not have.** The displacement is per
  vertex and `AssetManager::create_plane` is four of them, so a Gerstner ocean on it is a quad with
  four moving corners. `AssetManager::create_plane_subdivided(size, segments)` is the new
  primitive — same winding, same normals, same world-unit UVs, and checked against `plane_data`
  vertex for vertex at `segments = 1`. `water_demo` uses it (400 units / 200 segments) and is the
  first place the waves are visible at all.

  **The editor got a water pass in the same change, and had to.** `gizmo-studio` picks pipelines in
  its own passes and had no water branch — the same shape as its missing custom-material branch —
  but here silence was not neutral: water's instance flag went from `0.0` to `1.0`, and
  `shader.wgsl` reads `1.0` as *skip the lights and return the albedo*, so the editor's opaque pass
  would have turned the ocean into a flat rectangle, strictly worse than the accidental PBR it had
  before. Its test is worth a note because the obvious version passes while broken: brightness does
  not separate the two states (σ **8.99** broken against **11.62** wired — post-processing and the
  editor grid put variation in both), so the assertion is about *time*. Two seconds apart the
  editor's water differs by **4 633/16 384** pixels and **0** without the pass, with a water-free
  scene carried alongside as the control that the clock moves nothing by itself.

  Limits, recorded rather than discovered later: the water pipeline alpha-blends **and** writes
  depth (a surface, not a pane) and culls back faces, so `with_double_sided` is load-bearing here
  unlike on the transparent pipeline — hence `water_double_sided_pipeline`, for the swimmer looking
  up. Water casts no shadow, which also took it out of `classify_visibility_world`'s caster
  predicate — an off-screen water surface was being kept and uploaded for a shadow map nothing
  writes. It does not refract.

  This closes section F of `docs/CAPABILITY_GAPS.md` — the three subsystems that were finished,
  tested, exported and reachable by nothing. `deferred_rendering`'s measured table was re-run
  against the change: `Water`'s shadow column went from **−26.51** to **−2.50** against a fit noise
  floor of ±2.15 (it no longer casts), and it is now the only row that moves between runs, because
  it is the only one whose geometry depends on elapsed time.

- **The events had no reader: `PlayLoop` now rotates its event queues, and Lua can see the hits.**
  `Events<T>` is double-buffered — `send` writes this frame, `iter` reads the last one — and
  **something must call `update()` once a frame** or nothing ever becomes readable. Nothing did on
  this path: `App::add_event` is the windowed runtime's pump, and neither the editor's ▶ nor an
  exported game goes through it. So `physics_step_system` had been sending collision and trigger
  events into queues that never rotated, and the new hit events would have joined them.

  `PlayLoop` rotates them at the end of its frame, and **creates** the `HitEvent` queue if it is
  missing — the way `run_fixed_and_update` creates a `PhysicsTime` — because it is the only one of
  the three with no other way in. The other two are rotated only if the game asked for them, and
  that asymmetry is measured rather than tidy: `physics_step_system` clones every collision event
  into its queue, which in a 200-box tower is thousands of contact lists a frame.

  On top of that a script can now fight: `fighter.hits()` mirrors each resolved `HitEvent`
  (attacker, victim, the boxes involved, damage, hitstun, hitstop, move name), and
  `fighter.set_health(id, value)` is the write that spends one — an assignment, because clamping,
  armour, a block that halves it and death are the game's rules. The end-to-end test drives the
  whole chain from a `.lua` file: the script throws a jab, the engine resolves the hit and reports
  it, the script takes the health off — 92, not 100 (the event arrived) and not 84 (one hit per
  move).

- **A reliable network message was sent exactly once, ever.** renet splits the per-frame drive in
  two — the transport advances the netcode (encryption, keepalive, timeouts) and
  `RenetServer`/`RenetClient::update` advances each connection (reliability, RTT, the resend
  timer) — and Gizmo's wrappers called only the transport. Every connection's clock stayed at zero,
  so the reliable channel's resend gate never opened. Because that channel is *ordered*, the first
  dropped datagram stopped the peer receiving any further reliable message at all, the
  undeliverable backlog grew, and renet eventually disconnected it. Two lines, one per wrapper.

- **An object deleted during Play could fail to come back on Stop.** `SceneSnapshot::restore`
  walked the snapshot row by row and called `world.spawn()` for a dead id. The entity allocator's
  free list is FIFO, so that spawn could hand back the id of a row not yet processed; when its turn
  came, that row found its id alive — the entity another row had just been given — and wrote over
  it. Two rows, one entity, one object silently gone. Play-time entities make it easy to reach,
  since Stop despawns them first and their ids join the free list.

  Restore now assigns every row a target before writing anything: live ids are claimed, the rest
  get fresh entities, and the second pass never looks anything up by id. (A dead slot can still
  come back under a different id — that was already documented and is unchanged.)

- **Every rollback re-simulated one tick too many.** `RollbackManager::end_frame` labels a snapshot
  with the tick *just stepped*, so the state called "tick T" is the state at the **end** of T.
  `begin_frame` restored it and set `current_tick = T`, leaving the world one step ahead of what
  the counter claimed — and the host loop takes `latest_tick - current_tick` catch-up steps. A
  30-tick world rewound to tick 24 came back at 31 steps: a divergence that never reconverges, and
  that compounds per rollback, because the snapshots written during catch-up are labelled from the
  inflated counter.

  Fixed in `begin_frame` rather than at the call site, because the same public surface was lying to
  both callers — and the giveaway was that the crate's own integration test wrote the missing `+1`
  by hand (`ROLLBACK_AT - REWIND + 1`, under a comment explaining exactly why) while the engine's
  loop did not. That test now asks the manager where it is instead of recomputing it.

- **Every frame-time and FPS number the engine showed was a fragment of the real frame.**
  `Schedule::run` ended with `FrameProfiler::end_frame()`, which made the profiler's "frame" a
  schedule run. A windowed frame runs the fixed schedule `0..N` times and the update schedule once,
  and the loop then ends the frame itself — so `end_frame` fired **`fixed_steps + 2` times per
  rendered frame**, each one resetting the clock. The studio's status bar, the scene-view HUD and
  the Profiler panel all showed roughly half the true frame time and roughly double the true FPS,
  which is precisely the number a person opens that panel to trust.

  The same reset clears `active_scopes`, so a scope spanning a schedule run was destroyed by the
  run — including the windowed loop's own `"physics"` scope, which wrapped the whole fixed-step
  drain and could therefore never be recorded. Measured: the frame's scope list came back empty.

  The boundary now belongs to whoever owns the frame — the windowed loop (which already ended it),
  the headless loop and the reference server (which now do). A schedule run is not a frame.

- **A scene can hold a material at last: `MaterialDesc` + `gizmo_renderer::material_sync`.** The
  known exception written down that morning — "`Material` owns a live wgpu bind group, so a round
  trip loses PBR maps" — turned out to name its own fix. Everything else on `Material` is data,
  **including `texture_source`, the path the albedo came from**, so the description can be written
  and the bind group rebuilt.

  `MaterialDesc` is every field but the handle, and two passes keep the pair in step, both run by
  both draw paths: `resolve_material_descriptions` builds a material for every description that has
  none (a freshly loaded scene), and `sync_material_descriptions` writes a description back for
  every live material (so the next save has something to write). Materials built in code — the glTF
  loader, `Material::new`, the editor's ➕ menu — become saveable without knowing any of this.

  `From<&Material> for MaterialDesc` destructures the material **exhaustively, with no `..`**: a
  field added to `Material` and forgotten there is a compile error rather than a value that
  silently stops being saved. That is a guarantee no test could give, since building a `Material`
  needs a live GPU. A description with no texture, or one naming a file that will not load,
  resolves to the renderer's white 1×1 — a warning and a white surface rather than an entity that
  fails to appear. `Renderer::white_material_bind_group` is new and is what both cases use.

- **Three components the editor could add and a save silently threw away.** `ParticleEmitter`,
  `Terrain` and `BoneAttachment` were offered by the ➕ menu, added by the request handler, and
  absent from the scene registry — so authoring one, saving and reopening lost it without a word,
  because a component the registry does not know is simply not written. All three already derived
  `Serialize`/`Deserialize`; nothing structural had kept them out.

  Three lists have to agree here — what the menu offers, what "add" does, what a save keeps — and a
  new test in `gizmo-studio` holds the first to the third, reading the menu's list from the studio's
  own setup rather than restating it. `Material` is the one declared exception, with the reason: it
  owns a live wgpu bind group, so there is nothing to write, which is why a round trip still loses
  PBR maps.

- **GPU fluid rendered in a shipped game and showed nothing in the editor.** The last of the
  draw-path asymmetries, and the only one that was not a call away: the game path stepped the fluid
  and reconstructed its surface, the studio's pipeline did not mention `renderer.gpu_fluid` at all.
  Both halves are shared entry points now — `gizmo::systems::render::step_gpu_fluid` and
  `record_fluid_surface`, the shape `record_forward_decals` already had — and both paths call them.

  Two things fell out of doing it. **The viewport's fluid had to be gated on
  `Renderer::fluid_enabled`**, not on the fluid existing: `gpu_fluid` is `Some` on every native
  renderer (a 100 000-particle allocation made up front) and `fluid_enabled` is what says a scene
  wants it. Reading only `num_particles` would have run an SPH solve and a screen-space surface
  pass in every editor frame of every scene. And **`GpuFluidSystem::render_pass` was an empty
  public method** — "Fallback for compatibility, not used directly by SSFR loop" — called every
  frame from the game's forward pass, which therefore has never drawn a drop of fluid. The method
  and both call sites are gone; `render_ssfr` is what draws.

- **The two draw paths ran different per-frame drivers, in both directions.** Enumerating what each
  one actually calls turned up two more of the same defect on top of the state machine:

  - **`BoneAttachmentSystem` ran only in the editor.** It places every entity parented to a joint —
    a sword in a hand, a hat on a head — onto the pose animation just wrote. So an attachment
    followed the animation in the viewport and stayed frozen in an exported game: the mirror image
    of the state machine, which was engine-only. The game path runs it now, immediately after the
    animation systems and before anything reads a transform.
  - **`gpu_physics_submit_system` / `gpu_physics_readback_system` ran only in the game.** A scene
    using GPU rigid bodies simulated when shipped and sat still in the editor — whose own passes
    were already drawing from `renderer.gpu_physics`. Both are no-ops unless the renderer has a GPU
    physics world, so a scene that never asked for one pays nothing.

  The capability inventory could not see either: `BoneAttachment` and the GPU physics link are
  reached through systems and named in neither path's source, and the inventory only reports a
  capability known to exactly **one** path — one known to neither is silence. The driver list is
  guarded directly now, comments cut, both directions.

- **The editor's viewport ignored `time_scale` and kept animating through ⏸.** The engine's draw
  path advances skeletons by `Time::dt()` — the frame delta scaled and clamped — and skips at zero;
  the studio passed its own raw frame delta. Since `current_time += dt * speed` is the whole of the
  animation clock, that delta *is* the playback rate: a script calling `set_time_scale(0.5)` halved
  a game's animation and left the viewport running at full speed, and `0.0` stopped physics while
  the skeletons kept walking.

  `systems::simulation::animation_delta` decides it now, in three cases rather than the two the
  physics gate needed: ⏸ returns **zero**, because pausing stops `PlayLoop` while `Time` keeps
  advancing regardless — reading the clock alone would leave a paused editor animating. Editing
  returns the clock too, so previewing a clip still plays, now with the clamp that stops a two-second
  hitch jumping the pose two seconds forward.

- **An entity driven by an `AnimationStateMachine` animated in an exported game and stood still in
  the editor.** There are two skeletal drivers — `animation_update_system` for `AnimationPlayer`,
  `animation_state_machine_update_system` for the state machine — and the studio's pipeline called
  only the first. The engine's draw path called both.

  The guard that exists to catch exactly this could not see it. `render_parity.rs`'s capability
  inventory scans for `pub struct`/`pub enum` **defined in** `gizmo-renderer/src/components`, and
  the entire skeletal family is *re-exported* there from `gizmo-animation` — so none of those eight
  types was ever a subject. The scanner now collects cross-crate re-exports too, which is what
  turned this up. A second test pins the calls themselves with comments cut, because the inventory
  deliberately counts a name in a comment as knowing a type (a component touched only through a
  system cannot be named any other way) — and that is precisely how a comment about the drivers
  could satisfy it while one path never ran one.

- **A headless game had no clock at all.** The windowed runtime creates and updates a
  `gizmo_core::time::Time` every frame and feeds the fixed loop `Time::dt()` — the raw delta scaled
  by `time_scale` and clamped to `max_dt`. The headless runtime never touched `Time`: it handed the
  raw wall-clock delta straight to the fixed loop. So a server had no `Res<Time>` — no `dt()`, no
  `elapsed()`, no `frame()` — and `set_time_scale` did nothing there, `0.0` included, which is
  supposed to be pause. That is the same defect the headless loop's own comment records having
  fixed one layer up ("a plugin could not be written once and behave the same in both"), left
  standing one layer down.

  Both runtimes now take the simulated delta from one place, `gizmo_app::frame::advance_time`,
  which also removes the duplicate: the windowed loop had this inline. A source-shape guard pins
  both call sites, because neither loop can be driven from a test — one needs a window, the other
  never returns.

- **The editor ran the simulation at twice the rate an exported game does, and ⏸ did not stop
  anything falling.** `gizmo-studio`'s update hook called `cpu_physics_step_system(world, dt)`
  unconditionally, and then `handle_simulation` ran `PlayLoop::step`, which spends its own 60 Hz
  accumulator — so with ▶ down the world was stepped **twice per rendered frame**. Measured over
  60 frames (one second of wall clock) a falling body dropped **4.909 m** on the correct path and
  **19.530 m** on the ungated one: 3.98× the distance, which is 2× the simulated time through
  ½gt². The game you watched in the editor was not the game you shipped, which is exactly the
  drift `PlayLoop` was extracted to make impossible.

  The same line was why pausing did nothing to the world: ⏸ stops `PlayLoop` and nothing else ever
  sets `PhysicsWorld::is_paused`, so the "⏸ DURAKLATILDI" overlay was painted over bodies still
  falling under the editor's own step. Both are one gate:
  `systems::simulation::editor_owns_the_physics_step`, true only outside a play session. Edit mode
  is unchanged — stepping there is how a designer watches a stack settle.

  (The trace that led here claimed edit mode used a *raw variable* delta. It does not: the delta is
  clamped at `windowed/event.rs`, and `PhysicsWorld::step` never hands a variable step to the
  solver — it banks the delta and spends it in exact 1/240 s sub-steps. The premise was wrong and
  the defect underneath it was bigger.)

- **Lua can animate: the new `animation` API.** `ScriptCommand::PlayAnimation` and
  `SetAnimationSpeed` have had working handlers for as long as they have existed —
  `flush_commands` applies both to real `AnimationPlayer`s — and **nothing anywhere pushed
  either one**: no Lua binding, no Rust caller, no test. The engine could animate on request and
  had no way to be asked; `gizmo-animation`'s own docs name "the Lua `PlayAnimation` command"
  while explaining why a bad clip name is logged.

  `animation.play(id, name, blend?, loop?)` fills in the ordinary case (a 0.2 s cross-fade, and
  looping) so a locomotion clip is one call, and takes an override for a one-shot;
  `animation.set_speed(id, speed)` is the other half. The read side comes with it —
  `animation.state(id)` gives `clip`, `time`, `duration`, `speed`, `looping` and the full `clips`
  list, with `animation.clip` and `animation.is_playing` on top. The clip list matters: a name that
  matches nothing is ignored by the engine with a warning, so a script that wants to be sure checks
  rather than hopes.

- **Hits are resolved and reported: `gizmo_physics_dynamics::hit_detection_system` and
  `HitEvent`.** The fight subsystem's last missing link. A move now reaches its active window (the
  clock, above), and this turns that into "these two volumes overlap, once": it drives every
  fighter-owned `Hitbox::active` from the active window, tests the live boxes against everyone
  else's `Hurtbox`es, and reports each connection as a `HitEvent { attacker, attacker_hitbox,
  victim, victim_hurtbox, damage, hitstun, hitstop, move_name }` on `Events<HitEvent>`.

  **The engine reports; the game decides what a hit costs.** Nothing here subtracts health, applies
  hitstun or ends a round — death, armour, counter-hits and friendly fire are the rules of a
  particular fighting game. `damage` is the move's `FrameData::damage` scaled by the region's
  `Hurtbox::damage_multiplier`, so a head hurtbox with a 1.5× multiplier reports 12 for an 8-damage
  jab and the game spends it.

  Three decisions worth knowing, each with a test and a measured negative control:

  - **`Hitbox::move_name`** (new, `Option<String>`, `#[serde(default)]`) says which move a box
    belongs to; `None` means every move. The fight system deleted in `592bd6f` drove *every* box in
    a fighter's subtree from the active window, which is right for a fighter with one hitbox and
    wrong the moment a jab's fist and a kick's foot are both there.
  - **A move connects with a given victim once.** `FighterController::already_hit` records them,
    and the new `FighterController::start_move` (and the end of a move) clears it. Without it a
    three-frame active window reports the same hit three times, one per frame.
  - **Ownership is the nearest `FighterController` up the `Parent` chain**, so a fist parented to a
    fighter attacks for it, and a fighter's own hurtboxes are never targets.

  Geometry is the new `NarrowPhase::box_box_overlap` — the boolean sibling of `box_box`, sharing
  its axis construction and penetration test rather than copying them, stopping at the first
  separating axis and building no manifold. Verified to agree with `box_box` over 120
  configurations. Box poses are composed from the local `Transform` chain, so hit detection needs
  no transform-propagation pass; scale is ignored, which is what the engine's own debug gizmo
  already does.

- **A Lua script can read the fight, not just write to it: `fighter.state(id)`.** The read half of
  the fighting API used to be one boolean wide (`is_locked`), so a script could ask the engine to
  throw a jab and then had no way to learn what frame it was on, whether it was hitting, or when it
  ended — the whole point of frame data. `update_fighter_read_api` now mirrors the entire component
  each frame, in the same `table[entity_id] = value` shape as `entity._positions`:

  ```lua
  local s = fighter.state(id)   -- nil if that entity is not a fighter
  s.health, s.max_health, s.player_id, s.blocking, s.crouching
  s.hitstop, s.hitstun, s.locked
  s.move        -- nil when neutral: name, frame, total, startup, active, recovery,
                -- attacking (is_in_active_window), damage, hitstun_on_hit, hitstop_on_hit
  ```

  With helpers `fighter.is_locked`, `fighter.is_attacking` and `fighter.move_frame`. The one-bit
  `_is_locked` table is gone — it was a second source for a fact `_state` now carries. The snapshot
  is deliberately one frame old: the script pass mirrors at the top of the frame and the fight
  clock is spent at the bottom of it, which is the value a script reacting to its own move wants.

  `fighter.set_move` also gained two **optional** trailing arguments, `hitstun` and `hitstop` — the
  frames the move inflicts when it lands. Every Lua-authored move used to inherit `FrameData`'s
  20/5 silently, with no way to set or read them; a call that names neither still gets exactly
  that. And the input-buffer mirror now carries `just_released`, without which charge moves and
  negative-edge specials were invisible to Lua however carefully the buffer was filled.

- **The fight subsystem has a clock: `FighterController::tick`, `FrameData::total_frames` and
  `gizmo_physics_dynamics::fighter_frame_system`.** `tick` spends one fixed frame on one fighter —
  it counts `hitstop_frames`/`hitstun_frames` down and advances `current_move_frame`, ending the
  move after `total_frames()` of them, recovery included. `fighter_frame_system` is the thin ECS
  driver, registered by `GameplayPhysicsPlugin` alongside the vehicle and character controllers and
  called by `gizmo::systems::PlayLoop` on its fixed step — so the editor's ▶ and every exported
  game have it. Both are no-ops on a world with no fighters.

  It deliberately stops there: it does not fill `input_buffer` (which action names to record is the
  game's), does not pick a move from a button, and does not drive `Hitbox::active`. Those are the
  three halves of the system deleted in `592bd6f` that were game policy rather than engine clock.

- **A real low-pass for the underwater muffle, retunable while sounds are playing**
  (`gizmo_audio::filter::Muffle`, internal). rodio's `Player` hands out no way to reach the source
  it is playing, so a live filter has to be *inside* the source: `Muffle` wraps each decoder and
  reads an `Arc<AtomicU32>` cutoff per sample, making `set_underwater` one atomic store that every
  sound hears at once — including sounds started afterwards.

  Measured (Butterworth Q = 1/√2, 48 kHz, corner 800 Hz): 100 Hz passes within 1 dB, the corner is
  −3 dB, 6.4 kHz is below −30 dB, and bypass is sample-for-sample identical. The biquad keeps
  **per-channel** state, unlike rodio's own `BltFilter`, which runs an interleaved stream through
  one set of memories and so filters the right channel with the left channel's history.

  **Behaviour change:** the underwater muffle no longer slows playback to 0.85×. That was a stand-in
  for the filter rodio could not run live, and slowing playback is a pitch shift — it detuned music
  and dropped looped engine sounds a tone. Volume still drops to 0.4; the character now comes from
  the 700 Hz corner.

- **A mixer with buses: `gizmo_audio::Mixer`.** Named buses (`Mixer::MUSIC`, `SFX`, `UI`, `VOICE`,
  and any name a game invents — they are created on mention), a master gain, and mute flags that
  keep their gains so unmuting restores exactly what was there. A bus gain applies to sounds that
  are **already playing**, which is what makes it a settings-menu slider rather than a value read
  once at spawn. Reached through `AudioManager::mixer()` / `mixer_mut()`; a live sound is routed
  with `AudioManager::set_sink_bus`, and a scene-authored one through the new `AudioSource::bus`
  field (`#[serde(default)]`, so scenes saved before buses load onto `Mixer::DEFAULT_BUS`).

  Every volume and speed that reaches rodio is now **composed** in one place —
  `route.volume × bus × master × environment` — instead of being multiplied into the player by
  whoever ran last. See *Fixed* below for what that changed.

- **`Input::move_axis` / `blend_move_axis` — one movement read for the keyboard and the stick.**
  Returns `(x, y)` in the closed unit disc, `x` right and `y` forward, basis-free so the caller
  multiplies it by whatever right/forward vectors it already has. `MoveKeys::WASD` and
  `MoveKeys::ARROWS` are presets; `move_axis_with` takes any four key codes.

  It exists because **20 places** had written their own and they did not agree: five of them
  (`showcase`, `cpu_physics`, `ocean_scene`, `advanced_physics`, `demo/src/main.rs`) added a
  full-speed step per key from four independent `if`s, so **holding W and D moved 41 % faster than
  either key alone**, and nineteen of the twenty had no gamepad support at all. Three of those
  nineteen are engine code: **`SimpleApp`'s built-in fly camera, the studio's editor camera and
  `FpsLook` can now all be driven with a stick**, so a game built on any of them gets that without
  doing anything.

  `car_demo` deliberately still reads its keys directly, because a vehicle's throttle and steering
  are independent axes rather than a movement vector.

  `SimpleSceneState::fly_step` is new and public: the fly camera's per-frame step, lifted out of an
  `set_update` closure that could not be reached without a window. It is why the engine's own
  camera has tests at all.

- **`FpsLook::apply_stick_look` and `FpsLook::stick_sensitivity` — right-stick look for the
  engine's first-person controller.** `stick_sensitivity` is in **radians per second**, not the
  radians-per-pixel that `sensitivity` is, because the two inputs are different kinds of thing: a
  mouse reports how far it *has moved* (the frame's time is already in the number, so `apply_look`
  takes no `dt` and must not), a stick reports how far it *is held* (a rate, so `apply_stick_look`
  takes `dt` and must). Getting either backwards makes look speed frame-rate dependent.

  Keyboard behaviour is unchanged for the demos that were already correct — checked against their
  previous expression over all 81 key combinations, not asserted.

- **Input bindings as text, and a rebinding panel.** `ActionMap::to_named` / `apply_named` turn a
  map into `action → ["key:w", "pad:south", "axis:left_stick_x+0.5"]` and back, which is what the
  `NAMED_KEYS` / `NAMED_GAMEPAD_BUTTONS` tables were built for and what nothing could do until now.
  `apply_named` returns every entry it could not parse rather than dropping it — a typo'd binding
  is otherwise a control that silently does nothing.

  `InputBinding::captured_from(&Input)` is the "press a control now" read: press edges only, a
  default threshold for axes rather than however far the stick happened to be, and a fixed
  precedence so a key beats a resting stick. `ActionMap::add_binding` / `remove_binding_named` are
  the two edits a rebinding UI makes.

  `gizmo_editor::rebinding::ui_rebinding_panel` draws the rows. It takes the map and the input
  rather than owning them, so a game's settings screen can use the same panel.

- **A mesh inside a moved `.glb` is found again.** Scene asset identity covered files but not the
  meshes inside them: a sub-mesh is referenced by `gltf_mesh_<path>_<node>_p<n>`, which is not a
  path, so the registry answered nothing and the reference gained no identity. Stamping now uses
  the path inside the key, and repair **rewrites** the key around the file's new location rather
  than replacing it with the path — which would turn "the Body mesh in car.glb" into "car.glb".

  `MeshSource::split_gltf_key` / `gltf_key_with_path` are the shared parse, in `gizmo-core` below
  both consumers; the renderer's loader had its own copy and now uses this one.

- **`FpsLook` gained a look gate, sprint and configurable vertical keys — and its first caller.**
  `look_button` makes looking require a held mouse button (the mouse only; a stick is not gated),
  `sprint_key`/`sprint_multiplier` add sprinting, and `up_key`/`down_key` are configurable because
  ShiftLeft already meant descend and shift-to-sprint would have meant both. All three default to
  the previous behaviour.

  The three exist because the controller had **no callers at all**, and the first attempt to give
  it one showed why. `cpu_physics` is that caller now: −57 lines, and its state struct lost all
  four of its camera fields.

- **Gamepads in the browser.** The `gamepad` feature is no longer native-only: gilrs's wasm
  backend reads the Web Gamepad API, and the engine's side is identical on both targets.
  `demo-web` enables it explicitly, and CI lints the wasm arm with the feature on.

  Two browser-only facts, documented at the backend: the page must be a secure context, and the
  gamepad list stays empty until the player presses a button — so "no pad connected" is the normal
  first state on the web rather than an error.

- **Gamepad rumble.** `Input::rumble(weak, strong, duration_secs)` and `Input::rumble_pad` queue a
  request; `GamepadBackend::apply_rumble` hands it to the driver. The two motors are separate and
  named for the feeling — `weak` buzzes, `strong` thumps — because a game that sets only one is
  asking for a qualitatively different sensation, not a quieter version of the same one.

  It is a **queue** rather than state, which is what keeps three things from going wrong: a replay
  does not shake the controller (the queue is `#[serde(skip)]`), a dropped frame does not repeat a
  rumble (requests are drained), and losing focus clears pending ones and asks the driver to stop.

  **Known limitation, measured:** gilrs reports no force-feedback support for a Linux uinput device
  even when it advertises every capability bit gilrs's own test reads, so the device-level path
  could not be verified here — see docs/ENGINE.md §3. The engine's side (queue, clamps, focus-loss
  stop, one effect per pad, requests consumed even when unsatisfiable) is covered by tests.

- **`ColliderShape::Cone`.** Base at `-half_height`, apex at `+half_height`, axis local +Y —
  `Collider::cone(radius, half_height)`, the same convention as the cylinder. Convex, so it rides
  the existing GJK/EPA route.

  What is new is the support function, and it is the one part that must not be copied from the
  cylinder: a cone's extreme point in any direction is **either the apex or a point on the base
  rim**, never in between, because its radius shrinks to nothing at the tip. Everything derived
  from the shape got its own arm — volume (exactly a third of the bounding cylinder), an analytic
  inertia tensor (`I_y = (3/10)·m·r²`, and the transverse term taken about the collider origin
  rather than the centroid, which a cone's is not), an exact AABB (the union of a point and a
  disc), a ray test whose lateral quadratic is genuinely a cone's, the cloth pusher and the debug
  wireframe.

  Also fixed with it: `SimpleApp::spawn_textured_cone` gave a cone mesh a **sphere** collider under
  an `// approximation` comment, and `spawn_textured_cylinder` still did the same a day after
  `Collider::cylinder` shipped. Both now use their own shape.

- **`ColliderShape::Cylinder`.** Flat circular ends, axis along local +Y, built with
  `Collider::cylinder(radius, half_height)` — where `half_height` is half the *whole* solid,
  unlike `Collider::capsule`'s, which excludes the caps. The shape a wheel, a barrel or a column
  needs: a capsule of the same numbers rests a radius higher and rocks on its rounded end, and a
  box squares off a silhouette that is round.

  It is convex, so it goes through the existing GJK/EPA route; what is new is a support function
  whose radial and axial parts are chosen independently, which is what puts support points on the
  **rim** and lets a resting contact spread around the edge instead of balancing on a point.
  Everything a shape feeds got its own arm rather than a fallback: an analytic inertia tensor
  (`I_y = ½·m·r²`, `I_x = I_z = m(3r² + h²)/12`), an exact AABB, `πr²h` for volume, a ray test
  against the wall and both caps, cloth collision, the character controller's size derivation, an
  editable inspector row and a debug wireframe.

  `gizmo-studio`'s cylinder primitive now spawns one. It used to spawn `Collider::convex_hull` of
  the mesh's 24 ring points — a prism standing in for a circle, with an AABB-derived inertia.

- **`ColliderShape::Heightfield`** — terrain. `Collider::heightfield(heights, rows, cols, scale)`
  takes a row-major lattice of height samples centred on the collider's origin, with `scale` as
  (cell size in X, height multiplier, cell size in Z). Each cell is two triangles, dispatched
  per cell by the narrowphase and walked cell by cell (a 2-D DDA) by the raycast, so cost follows
  what a body or a ray actually overlaps rather than the size of the terrain.

  It is genuinely concave, which is the point: a body dropped into a valley rests on the valley
  floor. Any convex treatment — the shape's support function, a hull of its samples, its AABB —
  puts a lid across the dip instead, which is the "the car floats over the ditch" bug. The
  support function therefore refuses a heightfield the way it refuses a plane.

  Malformed input is inert rather than fatal: a sample count that disagrees with `rows * cols`,
  or a lattice too small for one cell, logs a warning and yields a field that collides with
  nothing. The cached bounds are `serde(skip)` and measured again on load, like the triangle
  mesh's BVH.

  Not covered: `Cone`, the third shape the 2026-08 audit listed.

- **Gamepads.** `Input` now carries connected controllers alongside the keyboard and mouse:
  `input.gamepad()` for the pad in use, `input.gamepads()` for local multiplayer, with named
  `GamepadButton`/`GamepadAxis` enums rather than opaque codes. `ActionMap` gained
  `bind_gamepad_button` and `bind_gamepad_axis` (an axis past a threshold, with real press and
  release *edges*), plus `watch_gamepad` so one map per player reads one pad. The Lua API gained
  `input.gamepad_pressed/just_pressed/just_released/axis/connected/name`, whose button names come
  from `gizmo_core::input::NAMED_GAMEPAD_BUTTONS` rather than a second transcription.

  The device side is `gizmo_app::gamepad::GamepadBackend` over [gilrs], behind the default-on
  `gamepad` feature (native only — the browser's gamepad API is polled, not evented, and is not
  wired). The windowed loop drives it: it pumps once per frame *before* the replay logic, so a
  recording captures the pad and a replay is not steerable, and it restores pad state on focus
  regain because a driver reading the device directly never stopped sending while the window was
  away and never announces what is still held on the way back. That restore replays the backend's
  own mirror of the event stream: gilrs reads nothing from a device when it opens it (measured —
  a pad holding its trigger at maximum reports no value at all until something moves), so a
  control already held when the game *launches* is invisible until it moves. Once seen, it stays
  known.

  Sticks are read through a **radial** deadzone with the remaining travel rescaled to a unit disc
  (`apply_stick_deadzone`, default 0.15) — a per-axis deadzone leaves a square dead region, so a
  stick pushed to `(0.14, 0.14)` reads as centred and one pushed to `(0.16, 0.14)` snaps to pure
  horizontal, and square-gated hardware reporting `(1, 1)` at full diagonal is a 41 % speed bonus
  for running diagonally. Triggers get their own smaller deadzone (0.05) because every hundredth
  there is throttle resolution.

  `car_demo` and `platformer` are playable on a controller: analog throttle and brake on the
  triggers, steering and movement on the left stick with the magnitude preserved (a light push
  walks), camera on the right stick, gears on the bumpers. The fighting-game motion buffer reads
  its frames through `ActionMap`, so a quarter-circle is enterable on a d-pad with no new code
  there at all — `a_quarter_circle_motion_can_be_entered_on_a_dpad` is the proof.

  Held state survives what it should and not what it shouldn't: focus loss releases the pad (an
  Alt-Tabbed game must not keep driving), and a controller unplugged mid-hold emits its release
  edges and centres its axes before disappearing, so a charge never sticks.

  [gilrs]: https://gitlab.com/gilrs-project/gilrs

- **Clustered light culling, and a light ceiling of 256** (`MAX_LIGHTS` 32 → 256). The view volume is
  cut into 16×9×24 clusters; each light is assigned to the clusters its sphere of influence touches;
  the deferred and forward lighting loops walk their own fragment's cluster list instead of every
  light in the frame. Per-fragment work is bounded by `clustered::MAX_LIGHTS_PER_CLUSTER` = 32
  regardless of scene light count, so the cap stopped being a frame-time budget in disguise.

  The assignment runs on the CPU (`gizmo_renderer::clustered::assign_lights`, a pure function with
  unit tests): measured 0.047 ms at 8 lights, 0.106 at 32, 0.201 at 64, 0.469 at 128, 0.764 at 256.
  The two cluster buffers live on bind group 0 because the web forward pipeline already binds four
  groups and WebGPU's baseline `maxBindGroups` is 4 — clustering therefore works in the browser too.
  `SceneUniforms` gained `cluster_dims` and `cluster_depth`, both derived from the camera.

- **Scenes can find an asset that moved (asset identity, path-authoritative).** `EntityData` and
  `MaterialData` gained `mesh_uuid` / `texture_uuid` (`serde(default)`, so every existing scene
  loads unchanged), and `SceneData::save_with_identity` / `load_into_with_identity` write and use
  them. The path is still what a scene names and what loads it; the UUID only speaks up when the
  registry reports a *different* current location for the same asset — i.e. the file moved with its
  `.meta` sidecar, which is exactly what a path reference cannot survive. A rename that leaves the
  sidecar behind orphans the identity and is not covered.

  The resolver is supplied by the caller through the new `gizmo_scene::AssetIdentity` trait, because
  `gizmo-scene` sits below `gizmo-renderer` and must not learn what an asset is;
  `gizmo_app::asset_identity::ManagerIdentity` is the implementation over `AssetManager`. **This is
  also the release where anything populates that registry at all** — no code anywhere called
  `AssetManager::scan_assets_directory`, so the scanner, the UUID resolver in `load_obj` /
  `load_material_texture` and the `.meta` sidecars on disk had never been connected. The studio
  scans its asset-browser root at startup (read-only — minting stays an explicit import), the
  exported runtime scans its own layouts, and an application that scans nothing behaves exactly as
  before.

### Fixed

- **A debug line drawn every frame was drawn twice on most frames.** The renderer cleared
  `Gizmos` only on frames that had stepped physics, so at 144 Hz over a 60 Hz step a line from an
  update system was drawn twice on more than half the frames (a moving one with a ghost a frame
  behind), and a line from a fixed-step system twice on a frame with two steps. `Gizmos` now keeps
  two lifetimes: `fixed_lines`, what the last physics step drew, kept until the next step (the
  frame loop calls `Gizmos::end_fixed_step`), and `lines`, cleared after every rendered frame.
  `vertices()` / `vertex_count()` give both. `physics_debug_system` also stopped logging at `info`
  on every call.
- **A replaced `MeshData` was never drawn.** The asset loader read an entity's `MeshData` only on
  the first frame it had no `Mesh`, so geometry rebuilt in code (a vision cone each frame) stayed
  as it was first uploaded. It now tracks which allocation each entity's mesh came from and uploads
  again when the data changes, releasing the upload no entity draws any more (the game path never
  ran `garbage_collect`, so replacing data every frame would have kept every frame's buffer), and
  emptied data removes the mesh. GPU-tested over fifty replacements: the mesh is the latest data's
  and the cache holds one upload; never re-uploading, or not releasing, fails it.
- **A `NavAgent` sent to the cell it stands in never arrived.** Its route is empty, and only the
  route-following branch checked for arrival: it stayed `Moving` with its target set, so a patrol
  whose first point was the guard's own spot never went on. A route-less agent arrives too now.
- **A `RigidBody` without a `Collider` stood still without a word.** The physics sync gathers bodies
  with colliders only, so such a body — a guard steered by its `NavAgent`'s velocity — is never
  simulated. It warns when the count of such bodies grows (once, not every frame).

- **Fixed, hinge and ball-socket joints broke at half their `break_force`.** Their shared point
  constraint skipped its linear rows while the anchors were within 0.1 mm — so a perfectly
  placed joint let its body fall a step before it pushed back, and then pushed back for the fall
  and the sag together. Measured on a 10 kg weight hanging from a ball socket: 196 N reported
  against the 98 N it carries, every step, independent of the iteration count; the threshold is
  compared with that number, so a joint rated for 150 N gave way under a 75 N load. The weight
  never fell asleep either. The rows run whatever the error now: 98 N, and asleep, and the
  first-step transient drops from 260 N to 100 N. (Rope and distance joints are one-sided limits
  and keep their behaviour — a rope that becomes taut still catches a falling body.)

- **A despawned body's joints tied its id's next owner to the partner.** Removing a body from the
  physics world left the joints attached to it in place, and joints find their bodies by raw id —
  so the next body to recycle the id was held by the dead body's joint. Measured: a body spawned
  15 m from the dead one's partner was pulled 2.5 m toward it in a second (and the partner toward
  it). Joints naming a removed body are removed with it now. Found sizing up a bridge-building
  game; a regression test spawns onto the recycled id and fails without the change.

- **The engine's warnings never reached a game.** No game set up a `tracing` subscriber (the full
  one is behind the default-off `tracing-layer` feature), so every `tracing::warn!` and `error!`
  in the engine — a texture that would not load, a navigation grid clipping the level, a route
  that hit the search cap — went nowhere. The windowed and headless runtimes now install
  `gizmo_core::logger::install_console_subscriber()` when nothing else has: events at `warn` and
  `error` (or the level `GIZMO_LOG` / `RUST_LOG` names; `off` installs nothing) go to stderr and
  to the log the editor console reads, with their fields appended. No dependency added — it is a
  forty-line `tracing::Subscriber`. Tested in its own binary.

  The first thing it showed: all eighteen games printed the same warning, `set_update replaced an
  existing update hook`, because each replaces `with_simple_scene`'s fly camera and variable-step
  physics with its own on purpose. `App::replace_update` says so and does not warn; `set_update`
  still warns (it was added for demos that lost their physics by accident) and its message now
  names `replace_update`. The games use it, and run 900 frames each with nothing printed.

  Then every demo, 300 frames each (136 of them, none crashed): eight more printed the same
  warning, all deliberately — seven call `simple_scene_update` at the top of their own hook, the
  way the warning advises, and `sprite_2d` drives its own camera and says why; they use
  `replace_update` now. Two (`system_forms`, `error_handling`) printed "`after('frames')` does not
  match" for a constraint that was being kept: the label lived in `PreUpdate` and the constraint in
  `Update`, and the scheduler only looked inside the phase. A constraint on a label of another
  phase is now told apart — `after` an earlier phase (or `before` a later one) holds by phase order
  and is silent; the reverse can never hold and is reported as such; a label nowhere is still
  "does not match". Tested both ways round, each wrong branch fails it. What remained were assets
  the repository does not ship (`AnisotropyBarnLamp.glb`, `scenes/main.scene`) and egui's note on
  an sRGB framebuffer.

- **A small viewport blacked out the main view.** As soon as any camera had a `viewport`, the
  frame went down the split-screen path, which drew only cameras with one — the primary camera
  without a viewport was skipped, and a minimap in a corner left the rest of the screen black.
  The primary camera without a viewport is now the whole target, drawn at its own `order`, so a
  small viewport with a higher order lands on top: picture in picture. GPU-tested (full view red,
  small view blue in its quarter, nothing outside it); removing the base view fails it. Found by
  `pist`'s minimap.

- **A car driven by `FixedPhysics` never moved.** `FixedPhysics::advance` — the fixed-step
  driver `SimpleApp` games use — stepped the rigid world only; the gameplay controllers
  (`VehicleController`, `CharacterController`, the fight clock and hit detection) run only in
  `GameplayPhysicsPlugin`, which nothing adds by default. So a car on this driver sat still with
  its throttle down (measured: z moved 8·10⁻¹² m in 2.5 s). Each step now runs them first, in the
  plugin's order, then the rigid step they feed. Found while sizing up a racing game; a test
  drives a throttled car through `FixedPhysics` and fails without the change.

- **`NavGrid::find_path` was 3.4× slower than it needed to be.** Every query filled three
  HashMaps (scores, parents, closed set), allocated a `Vec` per expanded cell for its neighbours,
  and hashed each neighbour's cell into `obstacles` up to three times. The search state is now
  dense per-cell arrays reused across queries (a stamp invalidates them), neighbours are generated
  in place, and walkability is looked up once per cell per query: 400 long routes on a cluttered
  200×200 grid, 726 → 211 µs each. The routes are identical — same cells, same order, same
  failures: a test runs 369 queries (open and cluttered grids, same cell, into a wall, off the
  grid, another layer) against the old search, kept beside it for that; a wrong walkability
  cache or a stale stamp fails it. A destination on another layer now returns `None` at once
  instead of after exhausting the layer.

- **A crowd replanned all at once, every half second.** Agents spawned or ordered together had
  their replan timers in step, so every `recalc.interval` all of them ran A* on one frame: 1000
  agents, 58 ms on every 30th frame against a 0.27 ms median. After a forced replan (new target,
  route used up, wall moved, first plan) the next scheduled one now waits for the agent's own
  slot of the interval, so the crowd's replans spread: the same 1000 agents run ~2.4 ms every
  frame and no spike after the first. A test counts replans per frame for 300 agents (≤ 30;
  without the slot, 300).

- **Agent separation scanned every pair.** `ai_navigation_system` found each agent's neighbours
  by checking every other agent: 0.83 / 13.1 / 53.2 ms a frame for 250 / 1000 / 2000 agents. They
  come from XZ buckets now — 0.07 / 0.29 / 0.58 ms (steering only; path replans are separate) —
  visited in agent order, so the result is bit-identical. A test steps a 120-agent crowd of mixed
  radii both ways and compares every velocity's bits; visiting only the agent's own bucket, or
  the buckets unsorted, fails it.

- **The cursor ray came from a stale camera position.** `pointer::cursor_ray` (and so
  `cursor_on_plane`) read the camera's `GlobalTransform` first, which in game code is a frame
  behind — a camera spawned this frame cast from the origin, and one following a player cast from
  where it was. It reads this frame's place through its parents now (`world_position`). Found
  writing `world_to_screen`'s example, whose freshly spawned camera projected nothing; a test pins
  it and the old lookup fails it.

- **A multi-part compound collider crashed the physics near any CCD body.** The CCD path's
  speculative contact handed a `Compound` to GJK whole, which violates `support_point`'s contract:
  a debug panic, and in release a zero support point — a wrong contact — on the first step a CCD
  body came near it. Every kinematic body turns CCD on, so a kinematic board made of parts
  (`labirent`) hit it on frame one. `Gjk::speculative_contact` now splits a compound into its parts,
  as the manifold path always has, and keeps the closest part's contact.
- **A ball caught on the seams of a tiled floor.** On a compound of boxes laid edge to edge, a body
  resting a hair inside the surface also touches the next box's top edge, whose normal leans back
  against the motion. Measured with a CCD ball down seventeen tiles: 1.01 m in two seconds against
  2.21 m on one slab (the analytic value). The narrowphase now drops a box part's edge contact when
  another part holds the body with a face contact on the same plane — a real edge (a step) is off
  that plane and stays: 2.03 m. Without CCD the tiles cost nothing either way (2.22 m). The last
  8 % was not the seams — see the next entry.
- **A speculative contact with nothing left to close was taken for a resting one.** When a CCD
  body arrives within the 1 cm skin, `Gjk::speculative_contact` may let it close nothing more, and
  wrote that as a penetration of `-0.0` — which is not `< 0.0`, the solver's test for a
  speculative contact. So the contact was solved as a real one: restitution allowed, and friction
  applied at its anchor, the dynamic body's **centre**, where an impulse has no lever arm — it
  does not spin the body, it takes its tangential speed. A CCD ball dropped 5 cm onto a tilted
  floor lost the 0.156 m/s it carried down the slope on landing and covered 2.03 m in two seconds
  instead of 2.23 m (the slab's 2.21 m; the slab run lands through a real contact and never saw
  it). Both halves are fixed: the gap is strictly negative, and a speculative contact gets no
  friction at all — the bodies have not touched, and the next step's real contact rolls it. The
  first suspect, the contact's below-1 mm normal fallback, was tried and changed nothing; tracing
  the step found one contact and a velocity set to exactly zero. Undoing either half fails a test.

- **UI boxes on one layer were painted in storage (archetype) order, not tree order.** A slot
  (`NodeBundle` + `DropTarget`) and the item inside it (`ButtonBundle` + `Drag`) live in different
  tables, and the table that came first painted first: in `birlestir` every slot covered its own
  item, leaving only its label visible. The facade's `ui_boxes` now walks the hierarchy — a
  parent before its children, siblings in `Children` order — and the renderer's stable layer sort
  keeps that order. Tested with the child's table created first (storage order gave
  `[3, 2, 1, 0]`).

- **Large imported meshes no longer draw a nonsense LOD.** `Mesh::new_indexed` (every glTF and
  OBJ import, every primitive) passed its de-duplicated vertex array to `Mesh::new`, whose LOD
  step reads its input as a flat triangle list — so a mesh with more than 20 000 unique vertices
  got a LOD1 made of every three consecutive vertices, drawn whenever it was far away. LOD1 now
  comes from the mesh's own indices, and the gate counts triangle corners on both paths
  (`LOD_MIN_CORNERS`), so indexed meshes past it get a real LOD: `create_sphere(1.0, 48, 72)`
  has one now (it had none — the gate counted its 3 575 unique vertices). LOD1 keeps 99.8 % of a
  sphere's surface area; the old reading covered 2 %.

- **Sky pixels are no longer lit as geometry.** The G-buffer's position target was cleared with
  `Color::BLACK`, whose alpha is 1 — and that alpha is the "something was drawn here" flag every
  reader tests. So no pixel was ever empty: the background was a surface at the camera with a
  zero normal, lit like one (it happened to come out near the intended dark grey), the empty-pixel
  branch never ran, and the volumetric pass gave every sky ray zero length, so god rays never
  reached the sky. Cleared to `TRANSPARENT` now. The background is the intended 0.05 grey
  (corner 41/43/46 → 42/42/42 under the vignette), and sky rays march `max_distance` — the
  volumetric step-count test re-measured 2755 → 16276 differing pixels, largest 6 → 32. **Visible
  change:** smooth metal that used to reflect that dark fake surface where it saw sky now
  reflects the environment and is brighter; the orthographic TAA shimmer probe re-measured
  33 → 50 working (131 broken) and its bar moved from 38 to 80.

- **A `Grid` material draws a grid in the game**, as it always did in the editor: `route(Grid)` is
  forward, and the game's forward pass binds `grid_pipeline`. It drew as a plain opaque PBR plane.
- **The game-path skybox draws** — `CAPABILITY_GAPS` §D10 had it drawing nothing, cause unknown.
  It no longer reproduces (a sky cube repaints the frame; `atmosphere` differs in 10066 sky
  pixels with and without its cube); `a_skybox_draws_in_the_game_path` pins it.

- **The deferred PBR path reads vertex colour**, at face value as `baked_lit.wgsl` does. A mesh
  with coloured vertices drew uncoloured in the game and coloured in the editor. The forward
  shader's rule that a near-black vertex colour counts as white is gone too — it turned a surface
  painted black white, and an uncoloured source is already white at import. Engine primitives
  are white and unchanged.

- **`Material::emissive` glows.** The deferred path never read the per-instance emissive that
  `with_emissive` sets (only `baked_lit.wgsl` did), and the forward shader read none at all; a
  glTF emissive was added to the 8-bit albedo, lit and clamped at 1. The G-buffer gained an RT5
  (`emissive`, `Rgba16Float`; `DeferredState::emissive_view`, 44 bytes per sample) that the
  lighting pass adds unlit and in HDR, and the forward shader adds the instance's emissive too.
  **Visible change:** glTF emissive surfaces are brighter than before, and PBR materials with
  `with_emissive` glow for the first time.

- **A plain `despawn` no longer leaves dangling hierarchy links.** The despawned entity is taken
  out of its parent's `Children`, and its direct children lose their `Parent` link and become
  roots. Before, both kept naming the raw id, so once it was recycled a parent listed a stranger
  as its child and orphans hung off — and inherited the transform of — whatever entity got it.

- **`motion_blur` demo: the camera never moved.** It was posed in PreUpdate and the simple scene's
  fly camera overwrote it every frame, so its "same pixels at sixteen times the speed" measurement
  was of a still camera. Posed in `set_render` now; re-measured.

- **Axis locks leaked through two position paths; a body locked to a plane drifted off it.**
  Locks are velocity-level, and the transform was moved past them twice: Heun's position step
  averages `pre_linear`/`pre_angular`, copied from the solver's output before locks run, and the
  contact solver's positional correction is applied to the transform directly. A box with
  `planar_xy()` dropped off-centre onto a sphere ended 4·10⁻⁴ off z = 0; it now stays at exactly
  0 (`gizmo-physics-rigid/tests/planar_xy.rs`, which fails with either fix removed). New
  `RigidBody::mask_locked` does the masking for displacements. Bodies without locks are
  bit-identical (`headless_stress_test` hash unchanged); locked bodies change slightly, by design.

- **A `PhysicsMaterial` component on an entity now sets its surface — for the contact solver and
  for vehicle tyres.** It is an ECS component, `world.add_component(ground,
  PhysicsMaterial::ASPHALT)` compiled, and nothing read it: the solver and the wheels both took
  `Collider::material`, which `Collider::trimesh` leaves at the default (dynamic friction 0.5). A
  downstream racing project measured the cost: every tyre held 0.5 / 0.65 = 77 % of its asphalt
  grip, and a car's lateral limit read 0.62 g instead of 0.84 g with the asphalt component on the
  road. The rule is now `Collider::material_with(component)` — the component wins — applied by both
  ECS→physics bridges (`physics_step_system`, and the wheels' first-frame ECS fallback), so a body
  cannot have one surface for collisions and another for tyres. Without a component nothing
  changes: `headless_stress_test` still hashes `A462C9EB8A09D5CA`.

- **`World::compact` promoted an invalid `EntityLocation` into a valid one pointing at row
  `u32::MAX`.** Reclaiming an empty archetype swap-removes it and moves the last archetype down
  into the freed slot, then renumbers the locations of every entity that archetype lists.
  `ArchetypeIndex::gc_empty_archetypes` did that one field at a time — `loc.archetype_id =
  target_id` — over whatever the slot happened to hold, and `EntityLocation::is_valid` inspects
  `archetype_id` alone. So a slot holding `INVALID` came back as a real archetype with `row`
  still `u32::MAX`, and `World::query_entity`, `World::get_component_ptr` and `Query::get` turn a
  row into an unchecked byte offset in both build profiles.

  The slot holds `INVALID` for an *orphaned row* — an entity listed in an archetype whose
  location does not name it. `World::despawn` builds one whenever an `on_remove` hook re-lists
  the dying entity; it names that in a `debug_assert` and leaves release behaviour unchanged, on
  the stated ground that the row is unreachable *because* its location is invalid, and
  `compact`'s own documentation called such rows harmless for the same reason. This write was
  what falsified that ground, from ordinary maintenance. The renumbering now touches only
  locations that actually name the archetype being moved. `entity_archetype` keeps its
  unconditional update, which is correct rather than an oversight: every id in `entities()` *is*
  held by that archetype whatever its location says.

- **A zero-sized component with an alignment was undefined behaviour on the query path.**
  `#[repr(align(16))] struct Marker;` is a legal component. `BlobVec` gave every column that owns
  no allocation the same base pointer regardless of its element — `NonNull::<u8>::dangling()`,
  address 1 — and this was documented as safe on the ground that the pointer "is never
  dereferenced". `query::fetch`'s `get_item` dereferences it for every row of a zero-sized
  column, and `get_slice` hands it to `slice::from_raw_parts`, which requires an aligned pointer
  even for a length of zero. A reference must be aligned for its type whether or not the type has
  bytes to read, so a plain `world.query::<&Marker>()` handed safe code a misaligned reference; a
  debug build aborts on it with `misaligned pointer dereference: address must be a multiple of
  0x10 but is 0x1`. The pointer is now the element's own alignment as an address, at all three
  places that install one — construction, the zero-sized branch, and the deallocation
  `shrink_to_fit` performs (which `compact` runs over every column on every GC tick).

  The same root had a fourth site: `ComponentSparseSet::clone_entry` passed address 1 to the
  component's cloner as a *destination* for a zero-sized type, and `ptr::write` requires an
  aligned destination too — so an over-aligned sparse-stored marker was undefined behaviour when
  cloned, which is what prefab instantiation and `ObjectPool` do.

- **`World::query_cached` silently missed every entity in an archetype created after its first
  call.** The archetype index memoises which archetype indices match a query type and invalidated
  that cache only when an archetype was *removed* or the world cleared. Creating one — which
  every first `spawn_bundle` of a new component combination does, and every `add_component` that
  migrates an entity into a shape no entity held yet — set nothing, across five creation sites,
  two of which push onto the archetype vector from `World` rather than through the index. No
  panic, no assertion, no `unsafe`: a public query returning fewer entities than it has.
  Creation now goes through one `ArchetypeIndex::push_archetype`, and a debug build re-derives
  the match list and compares rather than trusting it, so a sixth creation site added later
  cannot reintroduce this without a named failure at the query that suffered it.

- **The three component removals left two stale `EntityLocation`s behind when a component
  destructor panicked.** `World::remove_component`, `World::remove_bundle` and
  `World::remove_batch` migrate the entity to a smaller archetype and then repair three tables:
  the row of the entity that was swap-moved into the vacated row, the migrated entity's own
  location, and the archetype map. The removed components' destructors — the migration's only
  user code — ran *inside* `Archetype::move_entity_to`, before any of the three. A panicking
  `Drop` therefore escaped with the migrated entity still naming the row it had just left, which
  the swapped entity now occupies, and the swapped entity still naming a row the source archetype
  no longer has. `World::query_entity` and `World::get_component_ptr` index both with no bounds
  check in either build profile.

  This is the other direction of the invariant the entry below fixes, and it is invisible to that
  entry's check: every column already matches its entity list. `Archetype::move_entity_to_deferred`
  now returns a `#[must_use]` token instead of running the destructors, and each of the three
  callers consumes it after all three writes — so the drop glue runs over a world in which no
  table names a row that is not there. `move_entity_to` keeps the immediate disposal for
  `add_component` and `insert_batch`, whose target archetype is a superset of their source: they
  detach nothing and run no user code in the migration at all.

- **Six composite operations left the ECS indexable past the end of a column when a component
  destructor panicked.** `Archetype::len()` is its entity count, every query bounds itself by
  that, and the fetch path turns a row into a raw offset with no bounds check in either build
  profile — so an operation that shortened a column while the entity list still counted the row
  handed safe code a reference past the end of an allocation. All six ran their destructors, or
  a user `Clone`, while their parallel arrays still disagreed.

  The rule they now follow is that the entity list is the visibility switch: a removal shortens
  everything *before* any destructor runs, an addition pushes the id *after* every column is
  filled, and the removed values wait above the length where nothing can reach them.
  `Archetype::swap_remove_entity` splits into a detach and a drop; `Archetype::clear` and
  `ArchetypeIndex::clear_entities` empty every archetype before dropping anything in any of
  them; `ComponentSparseSet::remove` and `::clear` repair their four arrays first;
  `World::spawn_batch` stages its row and commits it last; `Archetype::batch_clone_row` abandons
  a half-cloned batch rather than leaving its columns torn against each other; and
  `World::clear_entities` performs every infallible reset before the two clears that run
  destructors, so an unwind can no longer skip the location table, the id allocator and the
  pending command queue.

  A panic on any of these paths now leaks whatever it did not reach — safe, and the only sound
  answer — instead of leaving something reachable and wrong. `ComponentSparseSet` also gained an `O(1)`
  debug-only length check across `dense`, `ticks` and `entities` that `insert` and `remove` run.

- **The last three sites where a panicking component `Drop` could corrupt the world — two of
  them real.** `add_bundle`'s *same-archetype* branch dropped every component the bundle names
  and refilled the slots one statement later, so a panic out of a `Drop` or out of a
  `Bundle` impl left slots that `entities` and the column both still counted holding a destroyed
  or uninitialised value. The old values are now duplicated bytewise into a row above `entities`
  — which no query can reach — before the write, and dropped after it, so the two possible
  outcomes are "the bundle did not land and every old value is intact" and "the bundle landed and
  what was not reached is leaked". `ComponentSparseSet::insert`'s overwrite branch had the same
  shape and is fixed the same way, using the dense array's own tail as the temporary rather than
  the allocation the engineering notes had assumed it would need; the incoming value's ownership
  now transfers on *entry*, which `World::add_component` had to be changed to respect.

  **The third was not a defect.** The `*ptr = component` assignments in `add_component` and
  `insert_batch` had been recorded as drop-then-move. Measured on rustc 1.98: they are
  move-out/write/drop, so the slot is never left destroyed. What *was* wrong is that the change
  tick was stamped after the user code, so a panicking `Drop` left the row holding a new value
  under its old timestamp — permanently invisible to `Changed<T>` and `Added<T>`. Both sites now
  write and stamp in one infallible step.

  Under it all, `Column::swap_remove_and_drop` now shortens its tick array before it runs the
  element's drop glue rather than after, so a panicking `Drop` can no longer leave a column's two
  halves disagreeing about how long it is.

- **A panicking component `Drop` could leave the engine running drop glue over uninitialised
  memory.** `World::add_bundle`'s migration branch extended every target column by a row, left
  the columns the bundle was adding uninitialised, and only then called user code — the `Drop` of
  each component carried across, and `Bundle::write_to_archetype`. A panic out of either unwound
  past the fill, leaving a row that `entities` counted and whose new columns held garbage; the
  world's teardown then ran the component's drop glue over it. Worse than a double drop, and
  reachable with no `unsafe` from the caller: `catch_unwind` is safe std and nothing promised a
  component's `Drop` would not panic.

  The row is now **staged rather than committed**. `Archetype::len` is `entities.len()` and every
  query bounds itself by it, so a column longer than `entities` is a row nothing can reach —
  only the drop paths follow a column's own length. The bundle therefore writes into a row no
  query can see, and a single store makes it exist. If anything panics first, every column's
  length goes back and the bytes above it are abandoned: that recovery is the same whatever was
  written, which is what makes it possible at all. It leaks what those rows owned, which on a
  panic path is safe and is the only sound answer for memory that is part live and part
  uninitialised with no way to tell which.

  Confirmed with Miri, not argued: the old ordering reports
  `Undefined Behavior: … memory is uninitialized`, and the new one is clean.

- **`World::reset_epoch` is new** — how many times `World::clear_entities` has run, and the one
  thing a cache keyed by `Entity` can check itself against. A clear resets the generation counter
  as well as the id counter, so every handle it destroys comes back **bit-identical** attached to
  an unrelated entity: `is_alive`, the usual defence against a stale handle, cannot tell the two
  apart by construction. That is why `clear_entities` has always had to warn about "a selection
  list, a cache keyed by `Entity`" in prose — there was nothing for such a cache to compare.
  Record it beside whatever holds handles and discard that when the two differ.

  `PoolManager` is the worked example and now closes its own case: it drops every pool when the
  epoch moves. `PoolManager::register_pool` takes a `&World` for this reason and no other — a
  pool registered *after* a clear is current rather than stale, and telling those apart needs the
  epoch recorded at registration.

- **An object pool could clone a stranger, or hand out a corpse.** Two independent stale-handle
  defects in `PoolManager`, both reachable without destroying the world:

  `ObjectPool` stored its prefab as a raw `u32`. An id carries no generation, so once the prefab
  was despawned and its slot recycled — and the allocator drains its free list first, so the very
  next spawn lands there — `instantiate` cloned whatever entity had taken the slot and handed the
  copy out as a pooled object. The struct's own documentation described this rather than
  preventing it. It stores an `Entity` now, and a pool whose prefab is gone reports `None`
  instead of producing something from a stranger.

  And a parked entity that died *while* pooled was still handed out. `destroy` refuses to park a
  dead entity, but nothing keeps a parked one alive afterwards, so the queue could produce a
  corpse — on which every later component insert silently does nothing, which is the exact
  failure the parking guard was added to prevent. Dead entries are now discarded on the way out,
  falling through to a clone if the whole queue is stale.

  `ObjectPool::prefab_id: u32` is now `ObjectPool::prefab: Entity`, and `ObjectPool::new` takes
  an `Entity`. Both are `pub`; the crate is `0.x`.

- **`WorldStats::sparse_component_bytes` is new** — the memory a `SparseSet` component actually costs,
  which the existing `component_bytes` could never show because it sums archetype columns and
  sparse storage lives outside them. It reports both halves: `dense`, which scales with the
  number of entries, and the reverse index, which is **four bytes per id up to the largest ever
  inserted** whether or not those ids still carry the component. The second is the one that
  surprises — a set with one entry can hold megabytes — and it is what `World::compact` truncates,
  so that reclamation is now visible in the numbers the engine prints about itself rather than
  only in a debugger.

- **`BlobVec::shrink_to_fit` contradicted its own zero-sized-type sentinel.** `new` sets a ZST
  vector's capacity to `usize::MAX` to mean "never needs to grow", and `grow` relies on it by
  returning early without updating it; `shrink_to_fit` wrote `capacity = len` instead. Nothing
  broke — `push` short-circuits on ZSTs before consulting capacity — but `World::compact` runs
  this over every ZST marker column on every garbage-collection tick, so the invariant was false
  almost everywhere rather than in some corner.

- **A component whose `Drop` panicked could be dropped a second time.** Dropping an
  already-dropped value is undefined behaviour, and two primitives in the archetype storage
  allowed it: `BlobVec::clear` set its length to zero *after* its drop loop, so a panic left the
  length untouched and the vector's own `Drop` re-dropped everything before the panicking
  element; `BlobVec::swap_remove_and_drop` dropped the victim before decrementing, so a panic
  left a destroyed value still counted. `clear`'s SAFETY comment asserted the opposite in so many
  words — true on the normal path, false on the unwind path.

  Both now do the bookkeeping first, so a panic **leaks** the remainder instead of double-dropping
  it, which is safe and is what `Vec` does for the same reason. Nothing was added: no guard, no
  `unsafe`, no cost on the normal path. It is the root under `Column::clear`, `Archetype::clear`,
  `ComponentSparseSet::clear`, `Column::swap_remove_and_drop`, `Archetype::swap_remove_entity`,
  `Archetype::move_entity_to` and `ComponentSparseSet::remove`, none of which needed touching.

  Reachable without `unsafe`: `catch_unwind` is safe std and nothing here promised a component's
  `Drop` would not panic. Three narrower shapes remain open and are listed in `docs/ENGINE.md`
  §3, along with a separate hazard the same sweep turned up — composite operations update their
  parallel arrays one at a time, so an unwind in the middle leaves them disagreeing.

- **Per-entity event listeners outlived their entity.** `World::observe` files a listener under
  an `Entity`, and nothing removed it when that entity was despawned — only `clear_entities`,
  dropping every listener for every event type. A game that pairs `observe` with destroying
  things leaked one entry per kill, for the life of the world. Sixty-four despawns left
  sixty-four entries.

  It was a leak and not a correctness bug: the key carries a generation and a despawn bumps it,
  so a listener filed under a dead handle could never match the id's next occupant. What blocked
  the fix was expressiveness — the listener map's values are per-event-type, so `despawn`, which
  has an `Entity` and no event type to downcast with, had nothing it could call. The map now
  holds a small trait object instead of `Box<dyn Any>`, recording the removal at registration
  where the type is still known; the same shape `ComponentInfo` already uses for drop glue.

- **`add_bundle` could strand an entity between two archetypes if a component's `Drop` panicked.**
  Its migration branch put the entity in the target archetype, then ran two pieces of user code —
  the `Drop` of every component carried across, and `Bundle::write_to_archetype` — and only then
  recorded the new location. A panic out of either unwinds past that record, leaving the entity
  listed in the target while its location still names the source, at a row that by then may not
  exist. The next structural touch reads that row.

  Nothing about this needs `unsafe` or breaks a documented contract: `catch_unwind` is safe std,
  and the crate nowhere promises a component's `Drop` will not panic. Measured with the old
  ordering: `entity 1 at archetype 2 row 0, location says archetype 1 row 1`. The location writes
  happen before the user code now — the same reordering `despawn` and `insert_batch` received,
  and the third and last place with that shape.

- **`insert_batch` cloned the component in the middle of a migration.** `T::clone` is user code,
  and it was called between the archetype move and the location write — the one moment where the
  entity has a row in the target archetype and a location still naming the source. Anything that
  re-entered the world from there saw the same inconsistency a `despawn` hook used to see. It
  needs the caller's own `unsafe` to reach a `&mut World` from `Clone::clone`, so this is not a
  soundness fix; the clone simply happens before the migration now, so the window does not exist
  rather than being hard to reach. Still one clone per entity.

- **A `SparseSet` `on_remove` hook saw the dying entity pointing at somebody else's row.**
  `despawn` swap-removes the archetype row, then runs the sparse `on_remove` hooks with a
  `&mut World`, and only cleared the location at the very end of the function. For the whole of
  that window the entity's location still named the row it had just vacated — a row that now
  belongs to whichever entity was last in the archetype. A hook doing anything that routes
  through the location, and `add_component` is enough, handed that row to a migration, which
  moves whoever is *in* a row rather than whoever the caller meant, and dragged an unrelated
  entity into the target archetype under the dying entity's id.

  The location and the archetype-map entry are now cleared as soon as the row is gone, so the
  hooks see an entity with no row and no location and the paths that ask either question agree.
  A hook that puts the entity *back* — `flush_spawn` on a deferred spawn does, and that is its
  documented purpose — cannot be caught by liveness, because the id is not retired until after
  the hooks; that one is a `debug_assert` at the despawn, so release behaviour is unchanged and a
  debug build names it at the cause.

- **A deferred spawn whose entity was destroyed before the queue ran still took a row.**
  `Commands::spawn` reserves the id and hands the handle out immediately, queuing the storage
  commit for later; despawning that handle before the queue is applied is ordinary use, and the
  queued `flush_spawn` then ran anyway. It consults neither the allocator nor the existing
  location, so it appended a row for a dead id — and because the despawn had returned that id to
  the allocator, the next `spawn` took it back and appended a **second** row, leaving the empty
  archetype listing one id twice with only the later row recorded. Anything reaching that entity
  afterwards reads or writes the wrong row. A flush for an id that is no longer alive is a no-op
  now; a second flush for the same live id — which the function's contract already forbade — is a
  `debug_assert` rather than silent corruption.

- **`spawn_batch` could write a batch into an archetype that has no columns for it.** It spawns
  its first bundle normally to discover the archetype the rest are appended into, and that
  spawn's `on_add` hooks run in between. A hook that *removes* the component it was just given
  migrates the entity to a different archetype — a perfectly valid location naming the wrong
  place — and the append loop then wrote into columns that do not exist there. It panicked with a
  message asserting the cause was SparseSet storage, which had nothing to do with it. The
  archetype is now checked against the bundle's own component set rather than merely for
  existence, and that panic message names both ways of reaching it.

- **A migration that moves the wrong entity now says so, at the line that caused it.**
  `Archetype::move_entity_to` does not take an entity — it takes a *row*, and moves whoever is
  sitting in it. Every caller has an entity in mind and derives that row from the entity's
  recorded location, so the two agree only while the location is fresh; when it is stale the
  migration moves a stranger and the caller files the new row under its own id, leaving two
  entities wrong and nothing to notice. That is not hypothetical — it is exactly what the
  duplicated-batch defect below did.

  It now returns a `Moved` naming the entity it actually took, and every call site
  `debug_assert_eq!`s that against the entity it meant. Nothing changes in release; in tests,
  under Miri and in CI a stale row is reported as `migration moved entity 3 while the caller
  meant 0: a stale row` at the migration itself, rather than surfacing later as whatever trips
  over the corruption first.

- **A duplicated entity in an `insert_batch` or `remove_batch` slice silently corrupted the
  world.** Neither grouping loop deduplicated, so one entity named twice in the caller's slice
  landed in its group twice. The migration loop reads each member's location fresh — and the
  first pass has just moved that location to the **target** archetype — so the second pass handed
  a target row to `move_entity_to` on the **source** archetype. That drags whichever entity now
  occupies that source row into the target and records the new row under the duplicate's id.

  Two entities end up wrong: the dragged one is listed in an archetype its own location does not
  name, and the duplicate's location points at a row it does not occupy. Neither panics. Every
  later read and write through those locations lands on a different entity's data — measured as
  `entity 0 sits at archetype 2 row 0 but its location says archetype 2 row 1`. Nothing in either
  function's documentation forbids duplicates, and a slice collected from two overlapping sources
  is an ordinary way to produce one. Duplicates are now collapsed rather than rejected.

- **Five places indexed the entity-location table raw, and each of them could panic.** Three
  share one cause, the fourth is its mirror image, and the fifth is a live crash in `spawn_batch`.

  **`remove_component`, `insert_batch` and `remove_batch` panicked on an entity that had been
  reserved but not yet flushed.** `Commands::spawn` hands out an id before the `flush_spawn` it
  queues has run. Between those two moments the entity is `is_alive` — it has an id and a
  generation — but owns no archetype row, and if its id is past the end of the location table it
  has no slot there at all. All three functions checked `is_alive` and then indexed
  `entity_locations[id]` **raw**, so the call died with `index out of bounds` rather than doing
  nothing.

  The two batch APIs are the likelier way to meet it: their grouping loops read the location raw
  *between* `is_alive` and the `loc.is_valid()` test that was meant to catch exactly this, so the
  guard ran one line too late, and a caller who collects a slice of entities needs only one
  unflushed member in it to take the whole call down.

  **`despawn` panicked when one of its own hooks cleared the world.** Its re-fetch of the
  location *after* the `on_remove` hooks — the read whose entire reason for existing is that a
  hook may have changed things, and which is commented "Re-fetch location safely" — was the raw
  one. `run_hooks` hands each hook a `&mut World` and `hooks.rs` documents them as free to spawn,
  despawn and mutate; a hook that reaches `clear_entities` empties the table, and the re-fetch
  then indexed a vector of length 0. The entry read forty lines above it is bounds-checked and
  carries a comment explaining why. The one added because state may have changed was not.

  **`spawn_batch` crashed when a hook despawned its first entity.** It spawns the first bundle
  normally to discover the archetype the rest are appended into. That spawn fires `on_add`/
  `on_set`, and a hook may despawn the entity it was handed — leaving the batch with no
  archetype. The location then reads `INVALID`, whose `archetype_id` is `u32::MAX`, and the
  append loop indexed the archetype vector with it: `index out of bounds` for any batch of two or
  more. A one-element batch hides it, because the loop body never runs. It now falls back to the
  per-entity path, which is the same answer the function already gives when it cannot use its
  fast path.

  All five now read through `World::entity_location`, the bounds-checked accessor that answers
  `INVALID` for an id past the end — which every branch below them already handled.

  **The class was already known**, which is the part worth recording: `add_bundle` carries a
  comment describing this exact entity and guards against it, `despawn` handles it, and both have
  regression tests. Three sites were simply missed. Found while auditing `entity_locations`'
  indexers for a *different* change — the one below, which reclaims the sparse index and
  deliberately leaves the location table for its own commit.

- **`World::compact` walked past one of the two largest allocations in the world.** Its
  documentation
  promised RAM "back towards the initial defragmented state"; it shrank the archetypes, the
  location table and the id allocator, and never touched sparse storage. A `SparseSet` component's
  reverse index is indexed *directly by entity id*, so its length is `largest id ever inserted + 1`
  rather than the number of entries — `remove` only writes an absent-sentinel into it, and nothing
  but `clear_entities`, which destroys every entity, ever gave it back. A world that had once
  spawned a million entities carrying such a component kept four megabytes **per component type**
  across every `compact`, and the studio calls `compact` from its garbage collector every three
  seconds.

  Shrinking the arrays would not have fixed it: a `Vec`'s doubling slack is bounded by the number
  of entries, so it reclaims a constant factor while the id-sized index stays exactly as long.
  What reclaims it is **truncating** past the last non-sentinel entry — a trailing sentinel and an
  id past the end of the vector already mean the same thing, absent — and every reader
  bounds-checks, so a short index reads as absence rather than as an error.

  **`World::entity_locations` is the same defect one size larger and is deliberately left for its
  own change.** It too is indexed directly by entity id, at 8 bytes per id against a sparse
  index's 4, and `compact` still only reclaims its slack. Truncating it is the same argument;
  it is not the same audit, because 29 of the 33 places that index it in code carry no bounds
  check, against the one that `sparse` has. `compact`'s rustdoc now says so rather than leaving the
  omission to be rediscovered.

- **A command queued before `World::clear_entities` was delivered to an unrelated entity after
  it.** This is sharper than an ordinary use-after-despawn. `despawn` bumps the slot's generation,
  so a stale handle stays dead and a queued command misses harmlessly; `clear_entities` resets the
  generations *and* the id counter, so the first entity spawned afterwards is `Entity(0, gen 0)` —
  the same 64 bits the closure captured. It does not miss. It gives a stranger a component nobody
  asked for, or despawns it.

  The queue is now discarded at the clear, not applied: applying would run a queued `despawn` and
  with it the `on_remove` hooks that `clear_entities` documents itself as not running. The
  function's own rustdoc had named "a queued `Commands` closure" as an example of the hazard while
  leaving the queue full.

  **One case is named rather than closed:** an `Events<T>` queue has the same defect and cannot be
  fixed at that layer. `CollisionEvent`, `TriggerEvent` and `HitEvent` all carry `Entity` handles,
  but `Events<T>` is an ordinary resource with no registry of which resource types are event
  queues, so there is nothing generic to drain — and unlike the per-entity observer map, whose
  whole contents could go, the resource map also holds `Time`, `Input` and the world's machinery.
  Both `clear_entities` and `ENGINE.md` now say so.

- **A malformed glTF file could abort the editor on import, or turn a few hundred bytes into an
  exponential number of GPU uploads.** The glTF spec says a document's nodes form a disjoint
  union of strict trees. Nothing enforces it: `gltf` 1.4.1 validates index bounds and vocabulary
  only — its whole error vocabulary is `IndexOutOfBounds | Invalid | Missing | Oversize |
  Unsupported`, the word "cycle" appears nowhere in `gltf-json`, and children are stored as plain
  indices resolved lazily. So `nodes: [{children:[1]}, {children:[0]}]` imports `Ok`.

  `parse_gltf_node` then recursed over `node.children()` with no visited set, no depth cap and no
  de-duplication, and the two malformed shapes broke it two ways:

  - a **cycle** recursed until the stack was gone — measured with the guard removed:
    `fatal runtime error: stack overflow, aborting`, SIGABRT. `gltf::import` runs on a worker
    thread, but this runs on the **main** one, so it takes the editor and its unsaved scene down.
  - a **DAG** — the same node index named as a child twice — terminates, and is the quieter and
    more expensive half: each path materialised a separate subtree, re-running the primitive loop
    and re-uploading its vertex buffers (`mesh_cache` is written at the end of that loop and never
    consulted before it). A file whose node `i` names node `i+1` twice turns N nodes into 2^N
    materialisations.

  One `HashSet<usize>` of node indices, shared across every scene root of an import, is both
  guards. For a conforming file it never fires, so nothing about loading a valid model changes.

  A second, independent walk in the same loader had the same gap in the other direction:
  `compute_armature_root_transform` climbs the node-parent map from a skin's first joint, and its
  only exits were reaching a bone of that skin or a node with no parent. A parent loop among
  non-joint nodes never left it — and this one *grows* while it spins, pushing a `Mat4` per step,
  so the failure is unbounded allocation rather than a stall. It now stops at the back-edge and
  keeps the ancestors gathered so far, which is the degradation `gizmo-animation`'s
  `SkeletonHierarchy::calculate_global_matrices` already documents for the equivalent bone-level
  walk: a partial transform, not a file that refuses to load.

  Both were found by the audit of the `Children`-cycle sweep below, looking for the walks that
  sweep's six-site list never named. They are the eighth and ninth.

- **The UI's clickable rectangle could stop matching its visible one, and an unstyled entity
  could take a child out of the layout tree entirely.** Both are consequences of the cycle guard
  added to `gizmo-ui`'s layout mirror in the entry below, found by the audit of that change.

  `ui_layout_system` mirrors the ECS hierarchy into taffy (step 3), lets taffy lay the tree out
  (step 4), then walks the tree again accumulating ancestor offsets so `Node.position` ends up in
  absolute window coordinates (step 5) — the field `ui_interaction_system` hit-tests against.
  Once step 3 started **pruning** the graph it mirrored, the two walks stopped agreeing:

  - step 3 claims a shared child at *push* time, so the shallowest reacher wins; step 5 read
    `Children` and deduped at *pop* time, so it could reach that child through a different
    ancestor. `local` is measured by taffy against the parent it actually gave the node, so
    adding it to some other ancestor's origin puts `Node.position` where the box is not. On
    `R.Children = [B, A]` with `A.Children = [B]`, `B` was laid out at the top of `R` but
    hit-tested over `A` — both siblings answering to `A`'s rectangle, and `B` unclickable. Step 5
    now walks the same pruned adjacency step 3 handed taffy, so the two cannot disagree; its own
    cycle guard is gone because that tree is a forest by construction.
  - `set_children` is a no-op for a parent with no layout node, but the pruning descent still let
    such a parent *claim* a child. An unstyled entity whose `Children` names a UI entity — which
    a scene file is free to say — took the child from the styled parent that could have held it,
    leaving it attached to nothing, never laid out, and its `Node` overwritten from taffy's zero
    default: a zero-size box at the window origin. Only tracked entities claim children now.
    Before the descent existed this could not happen, because step 3 iterated styled entities.

- **A cycle in the `Children` graph froze, exhausted or aborted the engine at seven different
  places — and the seven failed in three different ways.** `Parent`/`Children` can loop:
  `HierarchyExt::add_child` refuses to build a cycle, but `Children` is an ordinary component that
  `add_component` writes directly, and `SceneData::instantiate_entities` writes a scene file's
  parent edges verbatim with no cycle rejection anywhere on that path. A rig or a UI tree loaded
  from a file is exactly where one arrives.

  Which walk you hit decided what happened, so no single symptom describes the class:

  - **the two per-frame walks** — `gizmo-physics-rigid`'s compound-collider gather and
    `gizmo-animation`'s target resolve — *pop before they push*, so on the simple cycle A→B→C→A
    their **stack** holds one id for the whole infinite run. Whether *memory* is flat is a
    separate question the loop body answers: the physics one appends a sub-shape per child it
    visits, so the body being assembled swells while the step spins, and the animation one
    queues a boxed command per name-matched visit against a queue nothing drains until the
    schedule flushes — which a walk that never returns never reaches. Measured with the guard
    removed, ten seconds each: a cycle containing a track-named entity peaked at **523 MB and
    climbing**, the same cycle built from nameless entities at **5.4 MB, flat**. And the
    animation one is not a load-path risk that passes: resolution re-runs every frame while
    `target_entities` is empty, and a clip whose track names match nothing keeps it empty
    forever.
  - **the three `gizmo-studio` cascades** — delete, GC, selection highlight — each stepped an
    index cursor along a vector they never drained, so a cycle grew that vector until the process
    was killed. The delete cascade runs on a **Delete keypress** and the selection highlight runs
    **every frame per selected entity**, so selecting the wrong entity was enough.
  - **the two recursive sites** — `gizmo-editor`'s hierarchy panel, and taffy's `compute_root_layout`
    under `gizmo-ui`, which received the cycle because the layout system mirrored every `Children`
    list into the layout tree verbatim — end the process outright: no unwind, no `catch_unwind`,
    no chance to save the scene. In the editor. They do **not** end it the same way, which is
    worth knowing before writing a test for either: run with their guards removed under a 1 GB
    cap, the taffy one printed `fatal runtime error: stack overflow, aborting` and died on
    SIGABRT, while the editor panel never overflowed anything — egui allocates per recursion
    level far faster than it consumes stack, so the allocator killed it first.

  A **diamond** — the same id named by two `Children` lists — is the quieter half of the same
  defect. It terminates on its own, so nothing hangs; it just visits the shared child twice, which
  double-counted the delete cascade's report and added the same child collider to a compound
  rigid body twice, giving the body a doubled sub-shape nobody authored.

  Three of the sites now call one guarded walker, the new
  **`HierarchyExt::descendants_inclusive`** (root first, then breadth-first, cycle-safe and
  duplicate-free); the other four carry an inline `visited` set, because each needs something the
  shared walker cannot give — per-node work interleaved with the descent, a set threaded through a
  recursion, or a mirror rather than a walk. `gizmo-ui`'s mirror now descends from the roots with
  one shared set, which drops the back-edge instead of following it, and clears the child list of
  any styled entity no root reaches (layout nodes outlive a frame, so a list mirrored before the
  cycle appeared would otherwise put the cycle straight back).

  Regression tests at every site. The ones whose pre-fix failure is a hang rather than a wrong
  answer run their body on a worker thread behind a ten-second deadline, because a walk that never
  ends has no assertion to disagree with: the natural test does not fail, it *hangs*, and a suite
  that hangs covers less than one that goes red.

- **A breakable whose entity id had been recycled survived its own destruction — and an explosion
  in the same position re-detonated every frame.** ECS query iteration yields a bare `u32` with no
  generation, and both physics systems rebuilt an `Entity` from it as `Entity::new(id, 0)`. That
  is the right handle only while an id is on its *first* life. `World::despawn` bumps the
  generation and `Entities::reserve_entity` drains the free list before growing the id space, so
  the very next spawn after any despawn lands on a recycled slot at generation 1 — ordinary in any
  game that pools or destroys anything, not an edge case.

  Six sites, three symptoms, and they fail in opposite directions:

  - **the explosion-driven shatter** despawned through the stale handle. `World::despawn` skips a
    handle that fails its liveness check *silently*, so the original stayed in the scene while the
    debris still spawned and `is_broken` latched on it. Every damage path is gated on
    `!is_broken` and nothing ever clears it, so the survivor is **permanently undamageable**: one
    blast leaves a duplicate that gameplay can never remove.
  - **the explosion entity itself** was collected and despawned the same way, so a recycled one
    stayed `is_active` and **re-detonated on every subsequent frame**, re-impulsing bodies and
    re-damaging whatever survived the first pass — against `Explosion`'s own documentation, which
    promises it applies exactly once and then despawns.
  - **the collision path** fails the other way: there the stale handle was rejected by
    `get_mut_entity`, so a recycled-id breakable took **no contact damage at all**. That direction
    corrupts nothing, which is why it could sit unnoticed — an invulnerable crate reads as a
    tuning problem. The comment at that call site claimed the generation check was preventing a
    write into a reused slot; with the generation pinned to 0 it was rejecting every reused slot.

  All six now resolve through `World::entity`, which returns the id's current generation and
  `None` for a dead id — the documented way to turn a raw id into a handle, whose own rustdoc
  warns against fabricating one and notes that this class was already the root of several audit
  bugs. Four regression tests, one per site including the copy-pasted `entity_b` twin, each
  verified by reverting its own site and confirming it is the only test that goes red.

- **A component hook that despawned during `insert_batch`/`remove_batch` corrupted a later group.**
  Both functions compute *every* group up front and then process them one at a time, running each
  group's hooks before the next group starts — and `run_hooks` hands every hook a `&mut World`
  that the hook documentation explicitly describes as free to spawn, despawn and mutate. Nothing
  re-checked the snapshot, so a hook fired for one group could despawn a member of a group that
  had not been touched yet. A despawned entity's location is `EntityLocation::INVALID`, whose row
  is `u32::MAX`.

  Three symptoms, and **only two of them crashed**:

  - the migration branch fed `u32::MAX` to `move_entity_to`, which indexes `self.entities[row]`
    safely — a panic, and the mildest outcome;
  - the same-archetype overwrite branch fed it to `Column::get_ptr`, whose bounds check is a
    `debug_assert` and therefore **absent in release**: a write through a pointer
    `u32::MAX * size_of::<T>()` bytes past the column;
  - and with no crash at all, the target archetype is looked up from `group_entities[0]`, so a
    despawned *first* member made that lookup return `None` and the whole group was `continue`d —
    every live entity in it silently never receiving the component.

  Both functions now re-filter each group against liveness and current archetype before using it,
  which is also the only one of the three that a bounds check at the use site would not have
  fixed. Within a group there was never a window: its hooks run only after all of its entities
  have migrated.

  **The silent symptom is why the tests assert a survivor's write instead of watching for a
  crash.** Group order comes from a `HashMap` and differs run to run, so the first version of the
  overwrite test graded the fix on a coin flip: it passed **7 runs in 20** with the fix removed,
  because in that order the group was skipped rather than corrupted and nothing in the test looked
  at the entity that lost its write. Restructured so both orders fail, all three regression tests
  now fail 20/20 with their fix reverted and pass 20/20 with it in place.

- **`add_bundle` leaked the component it replaced — and the obvious fix was worse than the leak.**
  `Bundle::write_to_archetype` copies raw bytes into the archetype column, so it never dropped
  what it overwrote: every `add_bundle` that re-asserted a component the entity already carried
  leaked whatever the old value owned. A bundle used as a "set these fields" call — the common
  case — leaked once per call.

  Making the write an assignment, so that it drops before it writes, is the fix that suggests
  itself, and it is **unsound**. `Archetype::move_entity_to` extends *every* column of the target
  archetype by one row and fills only the ones the source also had; the rest it leaves
  **uninitialised below `len`**, for the bundle write to fill. So `row < col.len()` does not mean
  "this slot holds a live value" — it means "this slot is inside the column", and from inside the
  write a hole and a live value are the same thing. Assignment drops the hole, which frees a
  garbage pointer: `world.spawn()` followed by `add_bundle(e, (T,))` for any `T` owning a heap
  allocation aborted with `free(): invalid pointer`.

  **The whole suite stayed green under that**, because every component the tests hand to
  `add_bundle` is plain data whose drop glue is a no-op. What caught it was writing a test with a
  `String` in it.

  The distinction is recoverable, but only *before* the migration and only by the caller: a
  bundle component arrives at the new row alive exactly when the old archetype had a column for
  it. `add_bundle` now computes that set first and drops those rows itself — `drop_live_bundle_rows`,
  deduplicated by type, because `BundleExt::with` appends rather than substitutes and a bundle may
  legitimately name one component twice, where dropping one slot twice would be a double free.
  `write_to_archetype` keeps its `ptr::write` and now states the contract it was always relying
  on, and `move_entity_to`'s documentation says that it returns with a hole in the target — the
  omission that made the wrong fix look right.

  One regression test covers all three write shapes, because a fix that satisfies any two of them
  is exactly the fix that was wrong: filling a hole must not drop, replacing in place must, and
  replacing *across a migration* must. Each of the three has its own mutation that turns it red.
  A second test pins the one case that still leaks — a `with`-composed bundle naming the same
  component twice, which `DynamicBundle`'s own rustdoc has always documented as leaking — so that
  closing it later is a decision taken with a red test and an updated doc, rather than a silent
  side effect.

- **`clear_entities` left both of the world's per-entity maps behind, so the next entity spawned
  inherited a stranger's state.** It reset the archetypes, the entity locations and the id
  allocator, and touched neither the sparse-set component storage nor the entity-event listeners.

  Both are keyed by the entity, and `Entities::clear` resets the **generation** counter as well as
  the id counter — so the first entity spawned afterwards is `Entity(0, gen 0)`, the same 64 bits
  as the entity 0 that was just destroyed. That is what separates this from an ordinary `despawn`,
  where the generation bump is precisely what keeps a stale key dead forever.

  The sparse half was invisible in the worst way: nothing dangles and nothing panics, the new
  entity simply *has* a component it was never given. It corrupted the write path too, since
  `add_component`'s sparse branch reads "is this entity already in the set?" to choose
  add-versus-overwrite — so a genuine first attach looked like an overwrite and swallowed
  `on_add`. The listener half is louder: a `World::observe` listener registered against the old
  entity 0 runs for the new one, which the second half of this fix closes.

  `clear_entities` also gained the documentation it never had (its entire doc comment was "Clears
  all entities."). It runs **no hooks** — not `on_remove`, not the despawn hooks — where every
  other destruction path in the crate does, so a game that releases a physics body or a GPU buffer
  from `on_remove` leaks every one of them across a level change. That is a defensible choice
  about teardown cost; what it was not, until now, was a written one.

  Found by the sweep the sparse-set fix asked for. Two siblings from that sweep are recorded in
  `docs/ENGINE.md` §3 rather than fixed here: `World::compact` never shrinks sparse storage (its
  rustdoc, which promised otherwise, is corrected), and a queued `Commands` closure that captured
  an entity handle survives a clear and then lands on that handle's bit-identical replacement
  instead of missing harmlessly.

- **A `Parent` cycle hung the frame instead of ending the walk.** `World::trigger` followed the
  `Parent` chain with no visited set, so a cycle looped forever inside the dispatch. `add_child`
  refuses to build one, but `Parent` is a bare id that `add_component` will write directly, and
  `SceneData::instantiate_entities` writes the parent edges out of a RON file verbatim with no
  cycle rejection anywhere on that path.

  The guard is a `HashSet` allocated per walk and touched only when the event bubbles at all, so a
  targeted event pays for an empty `HashSet::new()` and nothing more.

  **The test fuses itself**, because the failure it guards against is not a wrong answer but the
  absence of one: an unbounded loop has no assertion to disagree with, so the plain version of
  this test does not fail, it hangs — measured, past 60 s before it had to be killed. The listener
  cuts the walk with the engine's own `stop_propagation` once the visit count passes what a
  two-entity cycle can honestly produce, and the overrun then arrives as a number in the assertion
  instead of as a stopped clock. A suite that hangs covers less than one that goes red, which is
  the argument `CLAUDE.md` already makes for `--no-fail-fast`.

  **The comment this fix first carried claimed too much, and is corrected here.** The three
  walkers next door do carry guards — `despawn_recursive`, `collect_hidden`, transform propagation
  — but they are not all of them, and writing "every other walker has one" would have told the
  next reader that an invariant is enforced somewhere when it is not. A sweep found **six**
  unguarded hierarchy walks elsewhere in the workspace: gizmo-physics-rigid's compound-collider
  gather and gizmo-animation's target resolve, both inside per-frame work; three studio cascades;
  and the editor's hierarchy panel, which recurses and so overflows the stack rather than hanging.
  Those are not fixed here; they are recorded in `docs/ENGINE.md` §3, together with two further
  findings from the same sweep — `gizmo-physics-rigid` despawning through fabricated
  generation-0 handles, and `insert_batch`/`remove_batch` not revalidating a group after a hook
  has despawned into it.

- **A nested `trigger` re-ran listeners that had already finished — the guarantee three documents
  promised was false.** `World::trigger` detached an entity's whole listener list once, then put
  each listener *back* as soon as it returned, inside the loop. So by the time the second listener
  ran, the first was live in the map again: a nested `trigger` at that same entity — precisely the
  case the termination guarantee is about — re-entered it.

  With two listeners where the second re-triggers at its own entity, the first ran **twice** for
  one logical event. With *k* such listeners the dispatch performs `2^k − 1` invocations instead of
  `k`; at k = 25 that is 33 million calls, a frame hang from a construct documented as terminating.

  **A test with one listener could never see it**, which is exactly why
  `a_listener_retriggering_its_own_entity_terminates` had been green since the day it was written.
  The put-back now happens after the loop, the way `run_hooks` and `trigger_global` already did it,
  which also fixes a second defect nobody had noticed: a listener registered from inside a dispatch
  used to land *in front of* the listeners that had already run, breaking the documented
  registration order. Two regression tests, one per defect.

  Found by an adversarial review of the observer arc before any of it was released; four of five
  independent review lenses converged on it.

- **`trigger_global` did not save the propagation flag**, so a global listener calling
  `stop_propagation` truncated whatever entity walk it happened to be nested inside. `trigger` had
  the save/restore from the start; the global path was simply left out of it. Same review.

- **⏸ did not reach the audio device.** `PlayLoop::step` is what drives audio and a paused editor
  does not call it, so pausing froze the frame and left the level's ambience playing over it.
  `AudioManager::set_all_paused` is the pause counterpart of `stop_all`, and the studio calls it
  every frame with the editor's own pause state — only a *change* is pushed to the sinks, which is
  what keeps a game's own `pause(id)` from being undone on the next frame.

- **`AudioSource::max_distance` was off by an order of magnitude, because rodio was attenuating
  underneath us.** The engine wrote a linear taper (`1 - d/max`) as the sink's volume, and rodio's
  `Spatial` source multiplies each ear by `min(1/d², 1)` on top of that. The curve anyone actually
  heard was the product, so a source authored to carry 100 m was at **0.9 % of its volume by
  10 m** — and turning `max_distance` up barely moved that, because the term shaping the falloff
  did not contain it.

  `spatial_gain` now cancels rodio's distance term and leaves the engine's taper as the curve, so
  the field means what it has always said it means. Cancelling can only undo an attenuation rodio
  is about to apply, so nothing gets louder than the volume it asked for — pinned by a test that
  sweeps 0–100 m. What survives from rodio is the part that is its job: the left/right difference,
  i.e. the panning, which is untouched because both ears scale by the same factor.

  **Existing games will hear 3D sounds carry further**, which is the fix rather than a side effect;
  a game that tuned around the old curve wants its `max_distance` values divided down.

- **Prefabs recorded no asset identity, so a model that moved broke every prefab built on it.**
  Scenes have been saved and loaded *with identity* since it existed — each asset reference also
  records the UUID of the file it names, so a later load can find that file if it has since moved
  — and the prefab path had none of it: `save_prefab` stamped nothing and `load_prefab` repaired
  nothing. A prefab is the **reusable** unit, so one moved model breaks it everywhere it is
  instantiated; it is the case identity exists for and it was the case that did not get it.

  `save_prefab_with_identity` / `load_prefab_with_identity` are the identity-aware halves, and the
  existing two now delegate to them with `NoAssetIdentity` — the same "one code path, two
  resolvers" shape the scene functions already use, so the two cannot drift. The stamping and
  repairing themselves are now free functions over a slice of entity records, shared by both file
  types for the same reason. A prefab written before today carries no UUIDs and loads exactly as it
  did.

- **Two of `AnalysisConfig`'s four fields were documented as live and were read once.** The type
  said "read every frame, so changing it mid-run takes effect on the next `collect`";
  `metric_history` was read exactly once, when the `MetricStore` was built, and
  `detailed_archetypes` once, when the built-in `EcsCollector` was registered. Turning either up
  in a running game did nothing and reported nothing.

  `metric_history` is live now (`MetricStore::set_capacity`, applied at the top of `collect`), and
  `detailed_archetypes` is documented as the construction-time exception it is — a
  `Box<dyn Collector>` cannot be reached back into, so the collector owns its copy.

  Both ring buffers also trimmed on an `==` boundary, which a ring that is *already* longer than
  its new limit never reaches: **lowering** either number would have stopped nothing and freed
  nothing, and the frame history would have grown without bound from then on. Measured, with the
  fix reverted: 41 snapshots kept past a limit of 5.

- **A `NavAgent` could not be added in the editor and could not be saved — while the inspector
  drew a full section for it.** "AI NavAgent" with max speed, steering force, arrival radius and
  live state has been in the inspector for as long as the component has existed, and there was no
  way to put one on an entity: not in the ➕ menu, not in the add handler, and not in the scene
  registry, so even a scripted agent vanished on save. It is in all three now, with a 🗑 in its
  section like every other addable component.

  What a file keeps is what an author sets — `max_speed`, `steering_force`, `arrival_radius` and
  the target. The path, the cursor into it, the state, the stall detector and the replan schedule
  are `#[serde(skip)]`: they describe a moment in a running simulation, and a file carrying them
  would load an agent that believes it is halfway along a route through a level that has just been
  rebuilt. `NavAgentRecalcState`'s `Default` is written out rather than derived for the same
  reason a derived one would be wrong: `interval: 0.0` means *replan every update*, i.e. a full A*
  query per agent per frame.

- **A scene's music never played: `is_3d = false` meant "not played at all".** The flag was
  meant to choose *how* a source plays — spatial, with a position and a Doppler shift, or flat.
  The spatial system's auto-start requires `is_3d` (correctly: a flat sound has no position to
  update), and nothing else started anything, so authoring music or an ambience track into a level
  produced silence in ▶ and in an exported game. `gizmo_audio::host::play_flat_sources` starts
  them now, and pushes `volume`/`pitch` to a live sink each frame so turning either has an effect
  on a sound that is already playing — the promise the spatial path already kept.

  It lives beside the device rather than beside the spatial system because a flat sound needs no
  camera and no transform: this is the half of scene audio a headless or render-less build gets.
  Proven on hardware by a test whose world contains **no camera at all**.

- **A scene could hold audio and never make a sound.** The editor offers an `AudioSource`, the
  inspector draws it, the scene format saves it — and `AudioManager` was constructed in exactly
  three places in the tree, all of them demos. Neither the editor's ▶ nor an exported game built
  one, so the system that reads those components returned on its first line, and Lua's
  `audio.play` took the same exit. The API existed end to end except for the end.

  `PlayLoop::step` now runs `systems::audio::audio_frame`, and the device half lives in
  `gizmo_audio::host` so the script path — which exists in builds with no renderer — shares it.
  The device is opened **only when the world has something to play** (an `AudioSource`, or a
  script that just asked), because opening one is audible on some backends and a game without
  audio should not hold it; and **only once**, because a machine with no device still has none
  next frame. That failure is latched in `AudioLoadState`, which also latches per-name load
  failures — otherwise a missing file is a warning per frame at 60 Hz.

  `AudioSource::sound_name` is now resolved **as a path** when nothing has registered that name,
  exactly as `MeshSource` is a path: a source saying `demo/assets/audio/engine.wav` plays that
  file with no game code at all. A name the game loaded itself is never re-read — embedded bytes,
  a wasm `fetch`, a differently-named file all win over anything on disk.

  Two more in the same corner. **⏹ now stops the sounds**: a snapshot restores entities, and the
  sinks are not entities — they live on the device behind a resource, so stopping a game used to
  leave its looping ambience playing over the editor for the rest of the session
  (`AudioManager::stop_all`). And **`AudioSource::_internal_sink_id` is no longer serialised**:
  saving a scene while playing wrote a live sink id into the file, and a reloaded *looping* source
  carrying one never started again — the spatial system only clears a stale id for a one-shot.

  Verified on real hardware, not only in the type system: two `#[ignore]`d tests play
  `demo/assets/audio/engine.wav` through the whole path and assert a live sink, and that ⏹
  silences a looping one.

- **No `NavAgent` the engine ever created moved, and the one path that could have moved them hung
  on a ground plane.** Two gaps stacked: `PlayLoop` — the editor's ▶ and every exported game —
  never ran the navigation systems, so agents were steered only by `gizmo-studio`'s update hook,
  i.e. only while the editor sat *stopped*; and underneath that, **nothing in the workspace ever
  constructed a `NavGrid`**, which `ai_navigation_system` returns on its first line without. Lua
  could ask for navigation (`ai.add_nav_agent`, `ai.set_target`) and the grid those need had no
  way into a world at all.

  `system::ai_frame` is now the one entry point — behaviour trees, then the grid, then the
  navmesh rebuild, then steering, in the order that works — and both hosts call it, with the
  editor's call on the same `editor_owns_the_physics_step` gate as its physics step so ▶ does not
  steer every agent twice.

  Three supporting changes, each measured rather than guessed. **A half-space `Plane` is no longer
  rasterised into obstacles:** its AABB is a ±10 km broadphase sentinel, so a rebuild that met a
  ground plane did ~8·10¹² cell insertions (measured: the regression test does not fail against the
  old code, it does not return — 90 s timeout, `EXIT=124`), and had it finished, every cell of
  every layer would have been an obstacle. The floor is not an obstacle; a half-space used as a
  *wall* is not one either, so model those as boxes. **Rasterisation is clipped to the grid**, which
  bounds a rebuild by the grid's size instead of the geometry's. And **`NavGrid` gained an
  `origin`** (`centred_on`, `fitted_to`): the grid used to start at the world origin, so the
  navigable area was the positive quadrant only and a scene laid out around the origin — the
  editor's default scene, every demo — had agents permanently out of bounds. `NavGrid::new` still
  leaves it at zero, so nothing existing moves.

  The studio's *Rebuild NavMesh* button used to answer "NavGrid bulunamadı! AI aktif mi?"; the
  honest answer was "no, nowhere". It now builds one fitted to the static geometry and says so.

- **The analyzer counted physics steps as frames.** `AnalysisPlugin` registered its collector on
  `AppParts::schedule` — the **fixed-timestep** schedule, which a rendered frame runs `0..N` times.
  So a frame that stepped twice produced two samples and a frame that stepped none produced zero,
  and every per-frame number the analysis panel and the JSON/CSV export reported was a count of
  *steps*. The collector is on `update_schedule` now, which runs exactly once per frame — what
  "collect every frame" always meant. The docs on the way in were stale too: they said
  `Schedule::run` calls `FrameProfiler::end_frame`, which stopped being true when the frame
  boundary moved out to the runtime loops that own a frame.

  The guard is a source-shape one (a behavioural version needs a runtime loop), and it exposed a
  second hole while being written: **`gizmo-analysis/app` is enabled by nothing in a workspace
  build**, so `cargo test --workspace` never compiled `plugin.rs`'s tests at all, and the `lint`
  job's `--all-features` only type-checks them. CI now runs `cargo test -p gizmo-analysis
  --features app` as its own step, next to the other default-off feature seals.

- **The studio could add a `FighterController` but not remove one, and never showed what the fight
  clock was doing to it.** Four inspector sections draw a 🗑 button; `scene_ops` had removal arms
  for three, so pressing Delete on a fighter logged "Component turu silinemiyor" at the user and
  left the component in place. The four are now pinned by one test together — the defect was an
  asymmetry between a list of buttons and a list of match arms, which is exactly what a
  per-component test misses.

  Two more in the same corner. **Adding two fighters produced two player 1s** (`default()` is
  always slot 1), and the studio's own fight HUD needs a p1 *and* a p2 before it draws anything —
  so authoring a versus scene the obvious way produced a HUD that never appeared; the add path now
  hands out the lowest free slot and reuses one that is freed. And **⏸ wiped the HUD**: the sync
  block asked `is_playing()`, which is false while paused, so every paused frame fell into the
  reset branch and the health bars vanished and the round timer snapped back to 99 under a pause
  overlay that was still being drawn. It asks `is_in_play_session()` now; only the countdown stops.

  The inspector's fighter section also draws the live half at last — the move in flight with its
  frame index, total and phase, the hitstop/hitstun counters and the lock — read-only, because
  `fighter_frame_system` rewrites them every fixed step. It had been drawing six authoring fields
  and not one of them, while its own documentation promised "the frame data of the current move",
  and it never drew `max_health` either: the denominator of the bar the fight HUD paints.

- **`PhysicsTime::alpha` promised an interpolation the engine cannot do, and now says so.**
  `gizmo_app::frame`'s documentation said an update system "can read `PhysicsTime::alpha` to
  interpolate between the last two simulated states" — the engine keeps **one**. There is no
  previous `Transform` anywhere in the workspace, so the renderer draws the pose the last fixed
  step left behind and holds it. Both alphas' docs now say what they are for, and cross-reference
  each other: `PhysicsTime::alpha` is the leftover of the caller's fixed step (60 Hz on the
  `App`/`PlayLoop` path), `PhysicsWorld::render_alpha` the leftover of `gizmo-physics-rigid`'s own
  240 Hz sub-step accumulator — two embedding levels, not two copies.

  What that costs is now measured and pinned in `gizmo-core`'s tests rather than argued about: at
  60 Hz physics on a 60 Hz display, nothing (every pose drawn exactly once, alpha never leaves
  0.0). At 144 Hz each pose is held for **two or three** frames in an irregular 3,2,3,2,3,2,2…
  pattern, so a body at constant speed appears to advance by different amounts on neighbouring
  frames; at 300 Hz the hold is a uniform 5 and there is no beat. And `alpha * fixed_dt` is how
  stale the drawn pose is — up to 16.7 ms at 60 Hz, which at 10 m/s is 16.7 cm, sawtoothing sixty
  times a second. Nothing was deleted and no behaviour changed; engine-side interpolation is a
  scoped follow-up with its trigger written down in `docs/ENGINE.md`.

- **A hitstop applied from Lua lasted forever, and no attack ever reached its hitting frames.**
  `FighterController` is a frame-counting state machine and **nothing in the engine counted its
  frames**: every write to `hitstop_frames`, `hitstun_frames` and `current_move_frame` anywhere in
  the workspace was a wholesale assignment — not one `+=`, `-=` or `saturating_*` existed. So
  `fighter.apply_hitstop(id, 6)` froze that fighter for the rest of the process rather than for six
  frames, `fighter.set_move` started a move that stayed on frame 0, and `is_in_active_window` — the
  function that says "this attack is hitting right now" — had never once answered `true` in this
  engine (it had no callers at all).

  The subsystem had every other half: the studio adds the component and draws a fight HUD from it,
  the inspector edits it, the scene format serialises it, and three Lua calls write it. The clock
  was written once (`334d6ed`) and deleted two days later by a refactor (`592bd6f`); its call site
  survived as a comment until `9cbdddf` swept that too. The engine's own default path — `PlayLoop`,
  which is both the editor's ▶ and every exported game — therefore ran a fighting API over state
  nothing produced.

  Regression tests drive the whole chain from a `.lua` file: a script's three-frame hitstop now
  ends after exactly three frames, and a 5/3/2 jab hits on exactly frames 5, 6 and 7 and is over
  after 10. Without the clock those two assertions read `[1,2,3,4,5]` (locked forever) and `[]`.

- **The underwater muffle did nothing to 3D sound, and made everything 2.5× too loud on the way
  out.** `AudioManager::set_underwater` multiplied every sink's volume by `0.4` and undid it with
  `2.5`, while `audio_spatial_system` overwrote that same volume with `attenuation × source.volume`
  every frame. Measured on a real device: a 3D sound went `1.00 → 0.40` on submerging and back to
  `1.00` **on the next frame** — so the muffle was unreachable for every 3D sound in the engine —
  and surfacing then multiplied by 2.5 regardless, i.e. 250 % of the volume the game asked for, out
  of a speaker. A 2D sound whose volume was set to `0.22` while submerged surfaced at `0.55`. The
  known symptom had been recorded as "a slight drift on surfacing".

  Volume and speed are composed from the mixer now rather than accumulated in the sink, so the
  order the modifiers arrive in cannot matter. Behaviour is otherwise unchanged: the same `0.4`
  turn-down and `0.85` slow-down, still idempotent, still applied to sounds that start while
  submerged.

- **A pitch of zero could still assert on the audio thread.** `sanitize_playback_speed` clamps to
  `0.01`, but the underwater slow-down multiplied *after* it: `0.01 × 0.85 = 0.0085`, small enough
  for rodio's `SampleRateConverter` to compute a source rate of 0 and trip its `from >= 1` assert —
  on the cpal callback thread, which takes playback with it. The clamp is applied after the
  environment multiply now, where the final number is.

- **Playing a sound leaked a routing entry per sound, forever.** The sink garbage collector dropped
  dead sinks but nothing dropped what the mixer knew about them; `clean_dead_sinks` now retires
  both together.

- **A Lua script could not drive a car, and could not set a field of view.** The same scan that
  found the silent audio API enumerated the whole command vocabulary: of `ScriptCommand`'s 42
  variants, 22 are applied inside the scripting crate and 20 came back to a host that dropped them.
  `PlayLoop` now answers seven — the three audio calls, the three vehicle calls
  (`vehicle.set_engine_force` / `set_steering` / `set_brake`) and `SetCameraFov`. The remaining
  thirteen are listed in docs/ENGINE.md with what each is waiting for.

  Two of the new ones carried **unit traps** that a straight assignment would have failed silently:
  `SetVehicleEngineForce` documents "negative drives it backwards" while `VehicleController::
  throttle_input` documents that a negative value is *not* reverse — so the naive mapping would have
  driven the car forwards at full throttle. It engages reverse instead. And `SetCameraFov` is
  documented in degrees while `Camera::fov` is radians, so a script asking for 60 would have got 60
  radians, unremarked.

- **A Lua script's `audio.play` made no sound — anywhere.** `audio.play` / `play_3d` / `stop` queue
  a `ScriptCommand`, and `ScriptEngine::flush_commands` returns the ones it cannot apply itself (the
  scripting crate does not depend on the audio subsystem). Both call sites in `PlayLoop` discarded
  that return value with `let _unhandled = …`, and no other consumer existed in the workspace — so
  the whole Lua audio API was a no-op in the editor's Play mode and in every exported game, while a
  unit test asserted that the command reached the queue.

  `PlayLoop` now answers them: `play`, `play_3d` against the same listener the spatial audio system
  uses, and `stop` through the new `AudioManager::stop_by_name`, which stops every live sound
  started from a given name — a sink id is what engine code holds, but a *name* is all a script has.
  Scene, dialogue, race and camera commands are still handed back deliberately: the editor must not
  switch scenes under the author.

- **A force or torque applied to a sleeping body did nothing at all.** `RigidBody::force_accumulator`
  and `torque_accumulator` are the public fields a game writes for a continuous push — a thruster, a
  wind volume, a conveyor — and the integrator returns early on `is_sleeping`, so the accumulator was
  never read; nothing woke the body either, because the sleep test looks only at velocity and a force
  is not one. Measured: a 1 kg box settled on a plate, given 50 N sideways for two seconds, moved
  **0.0000 m**; with a manual `wake_up()` it moved 92.7 m. So a continuous force stopped working the
  moment its target came to rest.

  `PhysicsWorld::step` now wakes any dynamic sleeping body whose force or torque accumulator is
  non-zero, which is the contract `apply_impulse`, `apply_force` and the explosion system already
  kept. Determinism unchanged (`A462C9EB8A09D5CA`).

- **Ten unused imports, a dead static and an unused binding, all in feature combinations nothing
  linted.** CI's lint job runs `--all-features`, so it never sees code a *smaller* feature set
  removes, and the feature-powerset job compiled those combinations with `cargo hack check`, which
  does not deny warnings. Asked with `-D warnings` for the first time, **66 of the facade's 150
  feature combinations failed** — ten defects in `crates/gizmo/src/bundles.rs` and
  `crates/gizmo/src/systems/physics.rs`, each repeated across the combinations that expose it, one
  of them a `#[cfg]` attached to the line below the import it was meant to gate. All fixed, and
  the powerset job now runs `clippy -- -D warnings` so the configuration cannot rot again (+20 %:
  49 s → 59 s over the 150 combinations, dependencies cached).

- **`gizmo-audio` was the one crate not on the `missing_docs` ratchet** (19 of 20 carried
  `#![warn(missing_docs)]`), while `docs/ENGINE.md` said the backlog was closed. The crate was
  already at zero, so the fix is one line and no documentation — but a crate at zero with no lint
  is a state, not a ratchet.

- **`PhysicsWorld::raycast_all` ignored `max_distance`.** It bounded nothing, so a body whose
  bounding box reached into range while its actual shape sat outside was returned anyway — the
  broadphase's limit leaking out as if it were the query's. A 1×1×20 box turned 45° and centred
  15 m away, queried at 10 m: `raycast` correctly answered `None`, `raycast_all` answered a hit at
  15.29 m. Now bounded by the surface distance, inclusively.

- **Applied forces were frame-rate dependent, and by a large factor.** The physics world runs fixed
  1/240 s substeps; the integrator drained `RigidBody::force_accumulator` on the **first substep**
  of each frame, so a body received `F·(1/240)` of impulse per frame instead of `F·frame_dt`. The
  same 10 N push on a 1 kg body for one second reached 9.95 m/s at 240 fps, 4.97 at 120, 2.49 at 60
  and 1.24 at 30 — the acceleration halving with the frame rate. Forces are drained once per frame
  now; every substep integrates `F·substep_dt` and the sum is `F·frame_dt`.

  `PhysicsWorld::apply_force` was never affected (it writes the velocity directly with a
  caller-supplied `dt`), and nothing in the workspace wrote to the accumulator — which is why this
  survived. The determinism hash is unchanged.

  It also removed most of the friction creep documented in docs/ENGINE.md §3: a box held at 99 % of
  its static limit drifted 15.2 mm over 200 s before and **0.010 mm** after, because the old drain
  delivered each frame's force as a kick that tripped the sliding branch of the friction cone four
  times a second.

- **`AssetManager::normalize_path` doubled the leading separator of an absolute path**
  (`/tmp/x` → `//tmp/x`). Lookups matched anyway, since both sides normalise, so the damage was to
  the path handed *out* by `get_path` — tolerated on Linux, a UNC prefix on Windows. `./demo/x` and
  `demo/x` also keyed the same file twice, which would have given one asset two identities.

### Removed

- **`Camera2D`, a second camera type for a capability `Camera` already has.** No draw path read
  it, and the trace that flagged it assumed wiring it meant writing a 2D pipeline. It does not:
  `Camera` has `ProjectionMode::Orthographic { height }`, builds a real `Mat4::orthographic_rh`,
  and the studio has a shortcut that toggles it — orthographic viewing works today. So this was not
  a type waiting for a feature but a second, unread implementation of one that exists, with a zoom
  where the other has a height.

  Safe to remove: four references (the scene registry, two re-export lists, half of one test), no
  reader anywhere, and the scene loader is infallible by design — an unknown component name is
  logged and skipped, so a scene saved with one still loads, without it. **Trigger to bring it
  back:** a real 2D pipeline — sprites, z-ordering, pixel snapping. A dedicated camera earns its
  place then; today `Camera` in orthographic mode draws the same picture.

- **`ScriptCommand::SetFightCamera`, dead at both ends.** Unlike the other open commands — a script
  can ask for those and the engine has not answered yet — this one could not be asked for either:
  no `api_*.rs` pushed it, and no arm matched it (it fell into `flush_commands`' catch-all, and the
  host's camera pass answers only `SetCameraFov`). Wiring it would have meant writing the
  camera-follow subsystem the engine does not ship, and a live replacement already runs in
  `gizmo-studio`, whose auto fight camera derives all four of the command's fields itself.

  **Trigger to bring it back:** the engine shipping a camera-follow system a script can point at,
  plus a game that wants to parameterise the framing. The first step that day is moving the
  studio's framing maths (midpoint, `separation.max(2.0)`, `(separation * 1.2).max(4.0)`, height
  1.8) into the engine — then the command drives something that exists, and the studio's copy goes
  with it.

- **`ScriptEngine::get_pending_audio_scene_commands` — a public method that returned an empty
  `Vec` and could not return anything else.** Its body was `Vec::new()` under two comments
  wondering when it should be called; its doc said it "returns the audio/scene commands pending at
  runtime". Nothing in the workspace called it. The commands it promised are the ones
  `flush_commands` hands back, and those now have a real consumer in `PlayLoop`.

- **`ScriptEngine::run_entity_update`, `ScriptContext` and `ScriptResult` — the second per-entity
  script protocol, whose last caller was deleted in `0de4bee`.** It marshalled a `ctx` table
  (position, velocity and nine hard-coded key flags) into Lua and lifted a `{position, velocity}`
  table back out, leaving the caller to apply it. The live protocol is `update_entity` →
  `on_entity_update(entity_id, dt, props)` with effects going through the command queue, which is
  what the editor's Play mode and every exported game run. Two protocols meant the next wiring
  could pick the dead one; the hard-coded `key_w`/`key_a`/… also duplicated the `input` table with
  a fixed set of keys, and *its* caller would have had to fill them by hand.

- **`gizmo_scripting::dummy_engine` and the crate's whole `cfg(target_arch = "wasm32")` arm.** It
  could not be compiled in any configuration: `cargo check -p gizmo-scripting --target
  wasm32-unknown-unknown` fails inside mlua-sys's build script ("don't know how to build Lua for
  wasm32-unknown-unknown"), and both consumers (`gizmo-app`, `gizmo-editor`) list this crate under
  `[target.'cfg(not(target_arch = "wasm32"))'.dependencies]`, so `cargo tree -p demo-web --target
  wasm32-unknown-unknown` shows it zero times. The drift proves it never compiled: the stub's
  `update_entity` took three arguments where the real one takes four, under a comment promising
  that identical signatures let calling code compile unchanged on both targets. Web builds are
  unaffected — the fallback that actually runs there is `gizmo-editor`'s per-item one, which *is*
  linted for wasm.

### Changed

- **`post_process::create_blur_buffers` returns the vertical step's buffer too** —
  `(h_buffer, v_buffer, h_group, v_group)` — and `PostProcessState` keeps it as
  `blur_v_params_buffer`. `blur_params_buffer`'s documentation said it held both steps; it only
  ever held the horizontal one, which is why nothing could rewrite the vertical step.

- **`Material` and `MaterialDesc` gained `blend_mode`**: a struct literal of either needs the
  field (`BlendMode::Alpha` is the old behaviour; `Material::new` and `..Default` paths are
  unaffected).

- **The editor draws unlit transparent materials with the unlit pipeline**, as the game always
  has. Its transparent loop bound the lit `transparent_pipeline` for every transparent batch, so
  an unlit, half-transparent material was shaded by lights in the viewport and not in the build.

- **`SpotLight` is no longer `Copy`**: it can name a cookie (`cookie: Option<String>`). `.clone()`
  where a copy was taken; nothing in the workspace needed one. `SceneSetupInputs` gained
  `light_cookies` and `collect_scene_lights` a `&CookieTable` — pass
  `renderer.light_cookies.table()`, or `Default::default()` for no cookies.

- **`FighterInputBuffer::check_combo_strict` matches a press edge only — holding the buttons is no
  longer performing the motion.** It used to accept `just_pressed || pressed`, which is not a
  looser reading of a motion but the end of order checking: a player merely *holding* Down, Right
  and Punch has all three in `pressed` on every frame of the buffer, so any order of them completes
  within three consecutive frames — the quarter circle, its reverse, anything. `max_gap` stopped
  meaning anything too, since a held button matches on every frame it is held. The function's own
  comment already said the safe rule was `just_pressed`; the code did the other thing.

  Real motions are unaffected — they are made of press edges, and the d-pad quarter-circle test
  that drives a real `ActionMap` through `update` still passes untouched. What is lost is a step
  whose edge fell outside the buffer's window, i.e. a button already held before recording began.

  This also closes a divergence nobody could see: the Lua `fighter.check_combo` has always matched
  press edges only, so the two implementations of one concept answered differently, and every combo
  test in the workspace drove one or the other, never both. A new cross-check test in
  `gizmo-scripting` runs seven scenarios through **both** and asserts the same answer.

- **Four source-shape guards were vacuous and now are not.** A positive `contains` over source
  text is satisfied by a comment, and each of these tests exists because a line was once deleted or
  made inert — the one state a comment cannot be told apart from. Commenting the guarded line out
  left `both_paths_size_the_instance_buffer_for_the_frame`,
  `the_gizmo_config_still_assigns_snapping`, `the_descriptor_is_sized_from_the_target_not_the_window`
  and `shader_shadow_fade_matches_the_rust_mirror` all green, with the defect each names reachable
  underneath. They cut comments before matching now, and each was re-broken to watch it fail.
- **A source ratchet keeps movement going through one function.**
  `crates/gizmo/tests/movement_input.rs` fails the build if anything under `crates/*/src` or
  `demo/src` reads a movement key without the shared blend. Its exception list documents the nine
  files that read movement-named keys for something else: throttle, turret aim, a dial, editor tool
  modes, a fighting-game binding table, and the platform layer's logical-key fallback.
- **Demos with a vertical movement axis (Q/E, Space/Ctrl) now clamp their movement vector to
  length 1 instead of normalising it.** Identical for keys — any non-empty key combination is
  already at least unit length — and a normalise would push a half-tilted stick back up to full
  speed, which removes the one thing a stick adds over a key.
- **The light ceiling is 32, and off-screen lights no longer take slots (`MAX_LIGHTS` 10 → 32).**
  The scene block grows to 2576 bytes (the uniform-binding floor is 64 KiB everywhere WebGPU runs)
  and costs nothing per frame — both lighting loops run to `num_lights`, so a scene with three
  lights pays for three. Lights whose sphere of influence misses the camera frustum are now culled
  before the cap is applied, so a level's worth of lights behind the player cannot crowd out the
  ones lighting the view. Going much past 32 needs clustered/tiled culling, which is not in this
  release.

### Fixed

- **A crate resting on a slope no longer runs away — the friction cone was choosing its
  coefficient from the wrong quantity.** With the default material (`μ_s` 0.6, `μ_d` 0.5) the
  friction angle is `atan(0.6)` = 30.96°, so a body at rest on anything shallower must stay put.
  It did not: measured on a 1 kg crate over 10 s, a 28° slope produced **26 m of slide and the
  crate leaving the plate**, and a 30° slope **77 m, still accelerating at 27 m/s**. Below
  `atan(μ_d)` = 26.57° the same fault showed as creep instead (2.8 mm at 25°, and 107 mm over
  200 s for a box held at 99 % of its static limit on the flat).

  The coefficients were never the problem: setting `μ_d = μ_s` made every slope hold, which is
  what identified the *transition* as the fault. The cone clamped to `μ_d·λ_n` whenever the
  **demanded** impulse exceeded `μ_s·λ_n` on a sweep — but `λ_n` fluctuates between sweeps and
  substeps, so a contact standing perfectly still was intermittently charged the dynamic rate and
  lost the `(μ_s − μ_d)·λ_n` of hold it was entitled to. Above the dynamic friction angle that
  slip feeds itself.

  The budget now comes from the contact's **actual tangential speed** (the model PhysX uses):
  static below `ConstraintSolver::static_friction_velocity_threshold` (new, default 1 cm/s),
  dynamic above it. All five friction solves in the crate — TGS sweep, block sweep, island sweep,
  the SI path and the standalone one-shot — went through five copies of the same four lines and
  now call one `friction_limit` helper.

  After: 28° slides 6.7 mm and stops, 30° slides 9.6 mm and stops, and flat-ground creep improves
  44× at 90 % of the limit and 7.5× at 99 %. Gated by
  `soak_and_golden::a_crate_holds_on_a_slope_below_the_friction_angle`. **Determinism is
  unchanged** (`headless_stress_test`, three matching hashes, `A462C9EB8A09D5CA`): its scenario is
  a 2000-box collapse whose contacts slide far above the threshold, so it runs the dynamic branch
  throughout. No golden scene needed re-blessing.

### Changed

- **Joints warm-start by default (`JointSolver::warm_start_factor` 0.0 → 0.5) — a physics
  behaviour change.** The mechanism (a λ-injection sweep before the iteration loop) already
  existed and was shipped disabled while the number was an open question. Measured on a 16-link
  chain at 10 iterations, settled: tip constraint error 0.01249 → 0.00881 m at a 20 kg tip and
  0.10359 → 0.06254 m at 200 kg. The injection sweep costs about one iteration and buys roughly
  four times what an extra plain iteration buys. It is a half rather than a whole because past
  that it buys jitter: at 1.0 the 200 kg chain's residual `max|v|` reaches 0.19 m/s while the
  error stops improving. Ordinary mass ratios pay nothing — residual velocity unchanged at 1e-4.

  Two golden joint scenes were re-blessed; the sharpest instrument in them moved the right way
  (arm error ×1000: 0.415 → 0.320 on the soft path, 0.847 → 0.487 on the legacy Baumgarte lever).
  Old → new values are recorded line by line in `golden_state.rs`. Determinism is unaffected
  (`headless_stress_test`: three matching hashes).

### Added

- **`Renderer::headless_device()` and `Renderer::new_headless_with_device(..)`** — build several
  headless renderers on one `wgpu::Device`. `new_headless` is now a thin wrapper over the pair and
  behaves exactly as before. This is what the test suites needed: a renderer per test (they carry
  TAA/GI history between frames, so sharing one breaks the "single frame from a clean state" the
  golden tests are written against), but *not* a device per test — one device per renderer is what
  made the GPU tests flaky at workspace scale and what makes a long sweep die outright
  (`radv/amdgpu: Not enough memory for command submission`, measured at ~17 devices).

### Removed

- **The GPU mesh-culling subsystem, which never ran.** `gizmo_renderer::gpu_cull` — `GpuCullState`,
  `MeshBoundsRaw`, `DrawIndirectArgs`, `WebProfile::gpu_cull_enabled` and `mesh_cull.wgsl` — was
  constructed for every renderer (a compute pipeline, three buffers, a bind group) and called by
  nothing: the render path had removed the pass itself, with the reason left in a comment there
  (`// GPU cull pass removed since we use CPU instancing`). CPU frustum culling is the live path
  and is unchanged. Bringing GPU culling back needs the *draw* side — indirect draws in the batch
  path, bounds uploaded per frame — and, by this project's own rule for optimisations, a
  measurement of what CPU culling actually costs first. The code is in the history.

### Changed

- **`Plugin` no longer names a runtime, so both runtimes can take plugins.** `Plugin::build` took
  `&mut App<State>`, and `App` is whichever runtime the feature flags selected — but the two
  runtimes coexist, so in any `window` + `render` build `headless::App::add_plugin` was `#[cfg]`-ed
  out of existence and a headless simulation inside a graphical application had to register every
  system by hand. `build` now takes `&mut dyn AppLike`, whose single method hands back the three
  things every plugin in the tree actually touched — world, fixed schedule, update schedule — as
  disjoint borrows (`AppParts`), which is what a plugin had with direct field access.

  `Plugin`'s `State` parameter is gone with it: no `build` body used it, so thirteen impls went
  from `impl<State: 'static> Plugin<State> for X` to `impl Plugin for X`. A plugin that needs more
  than `AppLike` — replacing the runner, say — is not a plugin: take the concrete `App` in an
  ordinary function (`cradle`'s headless server now does).

- **Studio's Build/Export ships your scene, not the engine's sample.** It built `demo` and copied
  that crate's default binary — `3d_scene`, a fixed floor/cube/light/camera that opens no
  scene file and runs no script — then copied the project's `scenes/` and `scripts/` next to it,
  where nothing ever read them, and said "Oyununuz hazır". It now builds `gizmo_runtime` (new, in
  `demo/src/bin/`), writes the world the editor is showing to `export/gizmo_game/scenes/main.scene`,
  and only claims the game is ready when the scene actually landed.

  The runtime's contract is the editor's Play mode, and not by resemblance: both drive the same
  `gizmo::systems::PlayLoop` — one accumulator, one step size, one script order — with only the
  reporting injected, because a broken script is a console line in the editor and a stderr line in
  a shipped game. "The exported game does what the editor showed you" is therefore not a promise
  to keep but a thing with nothing to drift from. (`PlayLoop` is new public API on the facade,
  behind the existing `physics` feature.) An exported directory is self-contained, so the
  runtime makes it the working directory and the editor's relative paths keep meaning what they
  meant; with no argument it opens `scenes/main.scene`.

### Fixed

- **A decal placed in the editor is visible in the editor.** Decals blend into the deferred
  G-buffer's albedo target, and the editor draws forward and fills no G-buffer, so a decal was
  invisible until the game ran — the author saw an empty floor and the shipped game showed the
  splatter. There is a forward decal pass now (`gizmo::systems::render::record_forward_decals`,
  `decal_forward.wgsl`): it reconstructs the surface position from the depth buffer the forward
  pass already writes and alpha-blends into the lit image, with the same volume test, projection
  and fade as the deferred one. Both passes read the world through one shared collector, so they
  cannot disagree about where a decal is.

- **Two of the engine's own assets said the wrong thing when they failed to load.** A scene from
  before components were stored as strings (`perfect_car.scene`) failed at the parser with
  `10:28: Expected string` — before the version machinery could say anything — and now fails as
  `SceneError::LegacyComponentEncoding`, which names the format and says what to do. A prefab that
  was not text at all (`prefab_8.prefab`, binary) reported "scene file I/O error" for a file that
  was present and readable; the not-UTF-8 case is now reported as the wrong-format failure it is,
  and that prefab — which every export copied — is deleted.

- **A per-entity script's commands land in the frame that issued them.** `entity.set_position` and
  its neighbours queue a command rather than writing the world, and the play loop flushed that
  queue *before* running the per-entity `on_entity_update` hooks — so everything those hooks asked
  for waited for the next frame's flush. Measured: an entity whose script set its position on
  frame 1 was still at the origin at the end of frame 1 and moved at the end of frame 2. Every
  per-entity script in the engine carried a frame of latency, in the editor and in exported games
  alike, and nothing caught it because the movement did happen — just late.

- **A windowed app no longer dies on a frame it could not present.** The egui frame runs at the
  top of the loop; when the swapchain image could not be acquired afterwards — an outdated
  surface, a resize in flight, and the first frame of a freshly mapped window — the loop returned
  early and dropped that frame's `egui::FullOutput`. egui hands each texture delta over exactly
  once, so this was not a skipped frame but a lost upload: debug builds died on epaint's
  `debug_assert!` (`cargo run -p demo --bin advanced_physics` panicked about a second after
  launch, and so did every other windowed binary), and release builds lost whatever that frame
  carried — a font atlas rebuilt on a DPI change never reaching the GPU means glyphs paint as
  blank boxes for the rest of the run. `EguiContext::render` had the same defect on the painted
  path: it applied the deltas by reference and never cleared them.

  A skipped frame now skips the pixels, not the uploads (`EguiContext::absorb_unpainted_frame`).

- **Screen-space reflections and screen-space GI reach the frame at all.** Both shaders tested the
  G-buffer's written-flag with a strict `> 0.5`, while `gbuffer.wgsl` packs that flag as
  `(0.5 + 0.49·anisotropy) + floor(100·subsurface)` — exactly `0.5` for an ordinary material, and
  exactly representable in the `Rgba16Float` target it is stored in. Every ray-march hit candidate
  was therefore rejected, both passes returned black, and their additive apply added nothing: a
  frame rendered with SSR and SSGI running was byte-identical to one rendered with the passes
  removed, on every scene measured. The entry gates in the same two shaders had always used the
  inclusive form, as do the other six readers of that flag; only the inner hit test disagreed.

  Games drawing through `default_render_pass` now get both effects (measured on a mirror floor at
  128×128: SSGI moves 12.2 % of pixels, SSR 2.6 %). `SimpleApp` and `with_scene_render` still
  switch both off deliberately, and the editor viewport never recorded them. Guarded by
  `screen_space_reflections_and_gi_reach_the_frame`.

### Changed

- **BREAKING — `PostProcessSettings` keeps only the editor's own two viewport toggles.** The nine
  graded fields (`bloom_intensity`, `bloom_threshold`, `exposure`, `vignette`,
  `chromatic_aberration`, `dof_focus_dist`, `dof_focus_range`, `dof_blur_size`, `film_grain`) are
  gone from `gizmo_editor::editor_state::PostProcessSettings`; what remains is `fxaa_enabled`,
  `ssao_enabled` and `ssao_strength`.

  They had to move because the struct is *editor state*: nothing wrote it to a file, its only
  reader was the editor viewport, and the engine's frame read a second unrelated copy off the
  `Renderer`. A look an author tuned was therefore gone at the next launch and absent from every
  exported build — while the panel editing it said in as many words that these were the *scene's*
  settings. The look is now `gizmo_renderer::components::PostProcess`, a component on the camera,
  and exposure stayed on `Camera::exposure` where it already round-tripped. Leaving the fields
  behind would have left sliders writing values nobody reads, which is the defect itself.

  **Migration:** read and write the camera's `PostProcess` (add one if the camera has none — its
  default is the engine's no-component behaviour, so adding it changes nothing) and use
  `Camera::exposure` for exposure. `PostProcess::clamped` carries the ranges
  `EditorState::validate_post_process` used to enforce.

- **BREAKING — `inspector::environment::draw_environment_settings` takes a `&World`.** It edits the
  active camera's components now rather than editor state, so it needs the world the camera is in.

- **BREAKING — `EditorState::validate_post_process` clamps only `ssao_strength`.** The rest of the
  clamping moved to `PostProcess::clamped` with the fields it applies to. It had to move rather
  than stay: a scene file has no slider bounds, so a rule that only ran in a panel would not cover
  a hand-written or generated scene.

- **An export ships `demo/assets/` under its own name.** It used to be copied to `assets/`, which
  broke every reference into it (see *Fixed*). Packages built before this change have their asset
  tree in the old place; rebuild rather than moving it by hand, because the scene inside the
  package names the new one.

- **A collider authored in the ECS reaches the solver whole.** `is_trigger` and `collision_layer`
  now survive the per-frame rebuild in `physics_step_system` (see *Fixed*). A game that set either
  field and had learned to work around it being ignored will see different physics: triggers stop
  pushing and start reporting, and layer filtering starts filtering.

- **`IsHidden` hides on the engine's draw path too**, not only in the editor viewport (see
  *Fixed*). A game that added the marker and still expected the entity drawn will now see it
  disappear — which is what the marker's documentation has always described.

### Added

- **`gizmo_renderer::components::PostProcess`** — the authored look (bloom, vignette, chromatic
  aberration, depth of field, film grain) as a component on the camera that renders it, registered
  in `full_scene_registry` so it round-trips with the scene. Its default is exactly what a camera
  without it gets, `dof_blur_size` included (0.0, because the renderer's `dof_enabled` is false and
  zeroes the blur), so adding one from the ➕ menu changes nothing until a slider moves.

- **`gizmo_renderer::components::active_camera`** — the one implementation of "which camera is the
  scene's": the one flagged `primary`, else the first, so the answer never depends on ECS iteration
  order. The engine's render path, the editor's viewport and the environment panel all ask it now,
  because a panel editing "the scene's camera" has to mean the camera the frame renders from.

- **`SpotLight` and `DirectionalLight` can be created in the editor.** Both were drawn by the
  engine and carried by the scene file, and neither was in the studio's `ComponentRegistry` — so
  neither appeared in the ➕ menu and the add handler had no arm for either. `SpotLight` also had no
  inspector section at all and could not fall through to the generic one, which looks a component
  up in that same registry. A scene that arrived without a sun could never gain one.

- **The export names the assets it could not package, and packages the ones it can.**
  `audit_scene_assets` walks the live world's reference fields — mesh sources in all three
  encodings, material and particle textures, terrain heightmaps, scripts, sounds — and every file
  outside the four shipped trees is either copied into the package **at its own relative path** or
  reported in the build log with the reason it could not be. Nothing is rewritten, which is what
  makes it safe: rewriting is where the hazards live (a glTF sub-mesh key with the path buried in
  its middle, an asset UUID that would drag the path back to the development tree). An absolute
  path and a `.gltf` with sidecars are refused rather than half-done, and a path containing `..` is
  refused outright — it would write outside the export directory. The final log line is
  `⚠ BUILD TAMAMLANDI — N varlık eksik` when anything is missing, instead of the unqualified
  celebration that used to follow an incomplete package.

- **`gizmo::systems::prefab::prefab_request_system`** — the resolver `gizmo-core` says the
  application must supply for `PrefabRequest`, run from `PlayLoop::step` (see *Fixed*).

- **`gizmo::systems::terrain::terrain_mesh_system`** — turns a `Terrain` recipe into the mesh a
  draw path can draw, on both hosts (see *Fixed*).

### Fixed

- **The inspector's "Trigger" checkbox never reached the physics world — and it was the third field
  lost by one line.** `physics_step_system` rebuilds each body's collider from the ECS every frame
  and did it with `Collider::from_shape(shape)`, which takes everything but the shape from
  `Default`. The `material` half of this was found and fixed earlier by appending
  `.with_material(...)`; the two nobody appended were `is_trigger` and `collision_layer`. A
  collider with the box ticked was rebuilt **solid** every frame, so the player hit the door sensor
  instead of walking through it — and because the pipeline chooses between a contact manifold and a
  `TriggerEvent` on that same flag, **no ECS body could emit a trigger event at all**, which is
  also why Lua's `physics.triggers` was structurally always empty. The gather now clones the
  authored collider and replaces only its shape, which closes the class rather than its third
  instance. No determinism change: for a collider with the default flags the rebuilt struct is
  bit-identical, and `headless_stress_test` agrees across three runs.

- **Texture streaming was deleting the paths the user had assigned.** The request stage marked a
  material as "already asked for" by clearing `Material::texture_source`, and nothing put it back —
  the apply stage writes only `bind_group`. `material_sync` copies the material into a
  `MaterialDesc` every frame, that is what a scene file carries, and on load it overrides
  `MaterialSource`. So opening a textured scene, waiting a few seconds and pressing Ctrl+S wrote
  away every albedo path in the file, and those objects reopened white. Nothing looked wrong while
  the editor was open, because the bind group was still installed. The dedup marker is now a set of
  `(entity, path)` pairs on `AssetServer`, keyed by path so re-assigning a texture is a new
  question rather than a permanently suppressed one.

- **Every texture assigned in the editor was missing from the exported game.** The export shipped
  `demo/assets` under the name `assets` and nothing rewrote the references — while the asset
  browser's workspace root *is* `demo/assets`, so a dragged texture is stored as
  `demo/assets/foo.png`. The shipped binary makes its own directory the working directory, looks
  there, and finds nothing. The package therefore opened untextured **on the machine that built
  it**. `every_export_dir_ships_to_the_path_the_scene_names` now holds the whole list to
  destination == source, because the same mistake is available to the next directory anyone adds
  and is invisible unless someone runs the exported binary.

- **The authored look was written to no file at all.** See *Changed* for what moved and how to
  migrate. The editor's viewport and the shipped frame also disagreed about *exposure* — the
  viewport drove it from the editor's own slider while the game read `Camera::exposure` — which the
  same change ends.

- **`Terrain` was a recipe nothing converted outside the editor.** The only code that turned one
  into a `Mesh` was `gizmo-studio`'s render file, driven by a queue of editor edits. Nothing pushed
  on **load**, and `Mesh` owns GPU buffers so no file can carry one — so a saved level reopened as
  an entity that says it is a terrain and draws nothing, and an exported game never had one. The
  new `terrain_mesh_system` is triggered by **presence** (`Terrain` and no `Mesh`), which is true
  on load, on export and after an add, where a queue of edits is true for none of them.

- **`IsHidden` was honoured only by the editor's draw loop.** The marker's own documentation says
  "do not display this entity", the hierarchy's 👁 and the H shortcut are built on it, and the
  engine's shared `collect_draw_items` never asked — so an object hidden in the editor came back in
  the Game panel and in the exported game, and a game calling `world.add_component(e, IsHidden)`
  got nothing.

- **The inspector's "Mesh Renderer" section reset on every save and reopen.** `MeshRenderer` was in
  no registry, so a LOD bias and a `Cast shadow` mode an artist set were simply not written. It
  came in by a different route than the components fixed earlier — `asset_loading` adds one beside
  every mesh it loads, so it is not in the ➕ menu and the menu-driven guard test could not see it.
  A second test now scans the inspector's own section calls, where every section must name the
  component it edits or say why the registry is not where its answer lives.

- **`entity.spawn_prefab` was swallowed rather than refused.** `flush_commands` matched the command
  and spawned an entity carrying a `PrefabRequest`, which had one producer and **zero readers**;
  the call looked applied and produced a named empty transform with no mesh, no collider and no
  warning. Unlike the script commands this engine drops on purpose, that one was not handed back to
  the caller and so was invisible. The key is read as a path — the one loader in the workspace takes
  one and there is no prefab catalogue to turn a name into anything else — and the prefab loads as a
  child of the requesting entity, keeping the name and position the request already carried.

- **Single-clicking a scene with unsaved changes did nothing at all.** The asset browser set
  `scene.load_confirm_dialog`, which had no reader anywhere: no modal, no load, not even a status
  line. It compounded — `has_unsaved_changes` is raised by the animation panel and the studio's own
  save path never lowered it, so one dragged keyframe disabled single-click loading for the rest of
  the session. Both halves are fixed.

- **The README badge asked for a Rust the workspace rejects.** It said 1.92+ against a 1.96 floor
  the same file states a hundred lines later.

- **The README understated the audio layer and `demo-web/README` contradicted itself.** The README
  said "there is no mixer, bus routing or DSP yet" while all three exist and run on the engine's own
  audio pass (a `Mixer` with `music`/`sfx`/`ui`/`voice` buses and a master gain, and a live low-pass
  biquad driving the underwater muffle). `demo-web/README` said audio was not enabled by that crate,
  ten lines under its own description of the beep that proves it is. Audio is **not** native-only:
  `gizmo-audio` has a wasm backend and `demo-web` enables the feature.

## [0.10.0] — 2026-08-16

### Changed

- **Graphics stack upgraded to `wgpu` 30 / `egui` 0.36 — and the MSRV rises with it,
  `1.92` → `1.96`.** This is why the release is `0.10.0` and not `0.9.2`: raising the minimum
  supported Rust version is a semver-minor change, and under `0.x` the minor position is the
  breaking one.

  The floor was measured across every dependency's declared `rust-version`, not guessed:
  `transform-gizmo-egui 0.10` asks for 1.96, the `egui` 0.36 family and `bevy_ecs` for 1.95,
  and `wgpu` 30 for only 1.87. The previous floor of 1.92 came from `egui` 0.34 the same way.

  Full set: `wgpu` 29 → 30, `naga` 29 → 30, `naga_oil` 0.22 → 0.23, `egui`/`egui-winit`/
  `egui-wgpu` 0.34 → 0.36, `egui_dock` 0.19 → 0.21, `transform-gizmo-egui` 0.9 → 0.10.

  The automated bump this replaces was internally inconsistent and could not build: it left
  `egui` at 0.35 while moving `transform-gizmo-egui` to 0.10 (which needs 0.36), and moved
  `wgpu` to 30 while leaving `egui-wgpu` at 0.35 (which needs 29) — two `egui`s and two `wgpu`s
  in one graph, whose types do not interconvert.

  Nothing about rendering changed on purpose. `SurfaceConfiguration::color_space` is set to
  `Auto`, the variant documented as reproducing wgpu's pre-30 behaviour, because a dependency
  upgrade is the wrong place to change how colour reaches the screen. The determinism hash is
  unmoved (`A462C9EB8A09D5CA`, 3/3).

### Fixed

- **`egui` texture deltas were being dropped.** `textures_delta.set` now carries a *list* of
  deltas per texture — a font atlas that grows in several regions in one frame arrives as
  several partial updates. Uploading only the first would have left the rest of the atlas
  stale: glyphs rendering as blank boxes a frame later.

- **`gizmo-animation` shipped to crates.io and docs.rs with no README.** It was the only one of
  the 19 published crates missing `readme.workspace = true`.

- **README images were broken on crates.io.** They were relative paths, which GitHub resolves
  against the repository and crates.io does not — it serves the README from its own domain, so
  `media/logo.png` became a 404. Now absolute.

- **The MSRV CI gate could have stopped guarding anything.** Its toolchain was pinned as the
  action ref (`dtolnay/rust-toolchain@1.92.0`), which Dependabot cannot tell from an action
  version; it opened a bump to `@1.100.0`, a Rust that does not exist. The toolchain is now
  derived from `rust-version` in `Cargo.toml`, so there is no constant left to drift.

## [0.9.1] — 2026-08-16

> **`0.9.0` never reached crates.io.** It was a local version bump — no `v0.9.0` tag, no
> registry upload — so the last published release is `0.8.0` and this is what follows it there.
> The `[0.9.0]` section below is kept as written: it documents real work, and rewriting history
> to pretend it was `0.9.1` would make the dated record wrong. Under 0.x semver `0.8 → 0.9` is
> the breaking-allowed step, which is what the `Sprite` removal needs, so nobody pinned to
> `^0.8` is upgraded into it.

### Removed

- **`gizmo_renderer::components::Sprite` — BREAKING.** An exported component that nothing could
  draw. Nothing in the workspace referenced it: not `default_render_pass`, not any engine system,
  not `gizmo-studio`, not the editor, not a demo, not even `gizmo-app`'s scene registry, which
  registers its sibling `Camera2D`. Attaching one to an entity rendered nothing and always had.
  Wiring it would have meant writing a 2D sprite pipeline — billboarding, layer sorting, atlas UVs,
  transparency — which is a feature rather than a fix, and one nothing in the engine or its
  consumers asked for. An exported component that cannot be drawn is a promise the API does not
  keep, and the 1.0 surface is the wrong place to keep it. Found by the sweep recorded in
  `docs/ENGINE.md` ("Written, exported, and not wired to anything").

### Added

- **`JointSolver::warm_start_factor`, default `0.0` — OFF, and whether to ship it on is not
  yet decided.** It is committed inert so the measurement phase can sweep it without a
  throwaway patch. A non-zero factor injects that fraction of the previous substep's λ in a
  separate sweep before iteration 0 (in-place injection is an exact algebraic no-op in this
  solver) and makes λ carried simulation state, which `WorldSnapshot` already covers. Do not
  raise it in library code.

- **A per-frame `Update` schedule.** `App` now carries two: `schedule` still runs `0..N`
  times per rendered frame at a constant `dt` (physics, unchanged — nothing moved out of
  it), and the new `update_schedule` runs **exactly once** per frame with the real frame
  delta. Register on it with `App::add_update_system`.

  This closes a defect that was hard to see and easy to blame on hardware. The single
  schedule ran only inside the fixed-timestep loop, so with the renderer's default
  `PresentMode::AutoNoVsync` pushing hundreds of frames per second against a 60 Hz
  accumulator, most rendered frames ran no systems at all. `Input` is captured once per
  rendered frame and its edges cleared once per rendered frame, but were consumed 0..N
  times — so keypresses and mouse motion on those frames were written and discarded with
  nothing observing them. Taps went missing; mouse-look arrived in fragments.

  `FpsLookPlugin` moves to the per-frame schedule for exactly that reason. Its placement
  is locked by a test: running the fixed schedule must not move the camera, running the
  update schedule must.

  The sequencing lives in `gizmo_app::frame::run_fixed_and_update` with seven tests that
  need neither a window nor a GPU — including the two that state the contract directly:
  nine short frames run the fixed schedule zero times and update nine times, and one long
  frame runs fixed four times and update once.

  `add_system` still targets the fixed schedule. Changing its default would have silently
  moved existing users' systems onto a variable `dt`.

- **Scene queries.** `QueryFilter` (layer mask, multi-body exclusion, trigger opt-in) plus
  `PhysicsWorld::raycast_filtered`, `overlap_shape`, `point_query`, `cast_shape` and
  `cast_body`, all broadphase-accelerated.

  The previous public surface was three unfilterable raycasts. A ray has no volume, so a
  character controller could not sweep its own capsule; without a layer mask every gameplay
  ray hit triggers, debris and the caster itself. The engine's own character and vehicle
  code shows what that cost: both bypass the broadphase and scan every collider in the
  world, every frame, because there was nothing to call.

  `cast_shape` marches over `NarrowPhase::test_collision` and bisects, rather than using
  `Gjk::conservative_advancement`. That routine is present in the crate but only correct
  for a head-on approach — with any lateral offset its step carries the shape into overlap,
  and `Gjk::distance` reports a positive distance for overlapping shapes instead of
  signalling penetration, so it concludes nothing was hit. Fixing it is tracked separately;
  the query layer does not wait on it.

- **`Material::ambient` and `Material::emissive` — the two knobs `MaterialType::BakedLit` was
  missing.** It was a bare multiply chain (vertex colour × instance albedo × texture, plus the
  sun's shadow term) with nothing in it that adds, so content authored dark could not be lifted
  from anywhere: the material had no term for it, and the ACES toe downstream
  (`aces(x) ≈ 0.214·x` as `x → 0`) takes back most of what a small lift would have gained.

  `ambient` is incident light and joins the baked term **before** the albedo/texture multiply,
  so a lifted surface keeps its own colour instead of flooding toward grey. `emissive` is the
  surface emitting and is added **after**, so a black wall can still carry a lit window — the
  relationship glTF's `emissiveFactor` has to base colour. The full expression is

  ```text
  rgb = (baked · (1 − 0.45 + 0.45 · sun_visibility) + ambient) · albedo · texture + emissive
  ```

  Both default to zero and both are floored at zero on the way to the GPU (the fields are
  `pub`, so the builders are not the enforcement point). With the defaults the expression is
  `baked · shade · albedo · texture` — the same bits as before, checked by
  `zero_knobs_reproduce_the_old_expression_exactly` rather than assumed.

  Exposure was already reachable and did not need a new knob: `Camera::exposure` is the single
  exposure applied over the whole composited HDR (the `1.15` in `post_process.rs` is only the
  buffer's initial content, overwritten every frame from the active camera; `Camera`'s default
  is `1.0`). `camera_exposure_brightens_the_frame` covers that end to end.

  Neither knob is scene-serializable, because `MaterialType::BakedLit` itself has no
  representation in `SceneData` — a pre-existing gap, documented on `MaterialSource::unlit`.

- **`MaterialType::Backdrop` — the scene's OWN painted sky/panorama geometry.** The engine had
  two materials that each got half of it. `Skybox` gets the depth right and then throws the mesh
  away: `sky.wgsl` contains no `textureSample` at all and never reads the vertex colour, so it
  paints a procedural gradient over whatever was drawn. `Unlit` gets the pixels right but is
  ordinary world geometry — it writes depth and does not follow the camera, so a backdrop panel
  stands *in front of* the world it is meant to sit behind, and a backdrop authored near the
  origin is left behind (and frustum-culled) once the camera drives away from it.

  `Material::with_backdrop(tint)` selects it. Four things travel together and are not separately
  settable, because seven of the eight combinations of them are bugs:

  * drawn **before** the world — `DrawLayer::Backdrop` in the game batcher's draw-order sort, a
    dedicated first loop in the studio pass. Not redundant with the depth pin: a transparent draw
    writes no depth, so a backdrop drawn after one would paint over it.
  * **locked to the camera** — `backdrop.wgsl` adds `scene.camera_pos` before the view transform,
    which cancels the view's translation exactly and keeps its rotation (`V·(x+c) = R·x`).
  * **never writes depth**, and every vertex is pinned to NDC `0.99999`, so it also cannot win
    the depth test against geometry the deferred pass has already put in the depth buffer.
  * the **mesh's own pixels**: `vertex colour × instance albedo × texture`, alpha included, with
    no lighting and nothing second-guessing a black vertex colour.

  Because the authored transform is not where the triangles land, culling and LOD go through
  `gizmo_renderer::backdrop::camera_locked_model` first; `classify_visibility`'s doc now says so,
  and a `Backdrop` never casts a shadow. Rendered evidence, not just state assertions:
  `a_backdrop_shows_the_meshs_own_pixels_and_stays_behind_the_world`,
  `a_backdrops_texture_reaches_the_screen` and `a_backdrop_is_locked_to_the_camera` drive the
  real `default_render_pass` into an offscreen target and read the pixels back, each with an
  `Unlit`/`Skybox` arm that reproduces the old behaviour.

  `SceneState` gains `backdrop_pipeline` (and `baked_lit_transparent_pipeline`); like
  `BakedLit`, `Water` and `Grid`, `Backdrop` has **no representation in a scene file** — the
  `MaterialData::unlit` encoding has no free slot — so a backdrop must be rebuilt by code after
  a scene loads.

### Changed

- **Vertex colour is RGBA.** *Breaking for code that builds `gpu_types::Vertex` by hand:
  `color` is `[f32; 4]`, not `[f32; 3]`, and `Vertex`'s stride is 96 bytes (was 92).*

  The alpha channel existed nowhere: the attribute was `Float32x3`, so a decal or skid-mark
  layer's soft edge never reached the GPU and the layer drew as opaque geometry over the road.
  Widening the attribute is half the fix — the other half is that `BakedLit` now has a
  **transparent pipeline variant** (alpha blending, no depth write, no culling) chosen by
  `Material::is_transparent`. Every other stage already routed such a material as transparent
  (sorted back-to-front, skipped by the z-prepass and the shadow pass); only the pipeline
  disagreed, and `blend: None` discarded the alpha the shader had been computing all along.
  Opaque baked-lit geometry keeps exactly the state it had.

  Shaders that do not want the alpha still declare `@location(1) color: vec3<f32>` — a vertex
  format may supply more components than the shader consumes (wgpu checks only the scalar
  *kind* for a vertex input) — so every shader reading the attribute except `baked_lit.wgsl`
  and the new `backdrop.wgsl` is untouched.

- **`BakedLit` takes the vertex colour at face value.** It used to rewrite a near-zero colour
  to white (`if length(baked) < 0.0001`), so that an importer which never set the attribute
  could not black out a model. Whether the attribute *exists* is a property of the vertex
  layout, not of a pixel value, and this engine has one layout that always has it: a source
  file with no colours is normalised to opaque white **at import**, which is the only place
  that knows it was absent. The consequence of the old test was that a surface an author
  painted black came out white. No in-tree mesh source produces a zero vertex colour, so no
  shipped scene changes; a project that relied on the rewrite must set white explicitly.

- **`InstanceRaw` carries `ambient` and `emissive`** — 128 bytes, was 96, and the instance
  storage buffer grows with it (~1.0 MB at the default 8192-instance capacity, was 786 KB).
  All ten shaders that index the buffer declare the two new slots; a missed one is a wrong
  element stride, so `every_instance_shader_declares_the_full_struct` checks all ten.
  `InstanceRaw::new` is the one place a `Material` becomes instance bytes, shared by the game
  and studio render paths.

- **Vehicle suspension rays go through the broadphase.** *Behavioural: a wheel can now only rest
  on a body the rigid pipeline simulates. Read the second half of this entry before upgrading a
  scene whose drivable surfaces are bare `Collider`s.*

  `vehicle_controller_system` used to clone **every** `(Transform, Collider)` entity in the ECS
  into an owned `Vec`, every step, and then scan all of it once per wheel. It now casts one
  `PhysicsWorld::raycast_filtered` per wheel, excluding the chassis — the scene-query layer added
  above, which existed precisely because this code had nothing to call.

  Measured on 4 098 colliders and one car, `--release`
  (`wheel_query_cost_scan_vs_broadphase`, `#[ignore]`d):

  | per step | linear scan | broadphase |
  | --- | --- | --- |
  | `Collider` clones | 4 098 | 0 |
  | colliders visited (4 rays) | 16 392 | 8 |
  | `vehicle_controller_system` | 0.434 ms | 0.002 ms |

  What a wheel can rest on changed, and the change is not cosmetic:

  * **Only bodies the solver knows about.** A `PhysicsWorld` holds what `physics_step_system`
    syncs into it — `RigidBody` + `Transform` + `Velocity` + `Collider`, minus `Pooled` and
    `IsDeleted`. A `Collider` + `Transform` entity with no `RigidBody` used to hold a car up
    while the chassis fell straight through it; now the wheels agree with the solver and ignore
    it. Every vehicle demo in this repo already gives its ground a `RigidBody::new_static()` and
    a `Velocity`, so none of them move. If yours does not, add them — or keep calling
    `update_vehicle` (unchanged, and still the ECS-free entry point) with your own collider list.
  * **One step of latency on newly spawned geometry**, which becomes visible to wheels after the
    next `physics_step_system`. Before the world's first step the system falls back to the old
    ECS scan, so "spawn a car, read `is_grounded`, then start stepping" is unaffected.
  * **The wheel sees the solver's collider**: the entity's shape merged with its children into a
    `Compound`, carrying its `PhysicsMaterial`. Consequently an ECS trigger volume that also has
    a `RigidBody` is now drivable, because `physics_step_system` drops `is_trigger` (and
    `collision_layer`) when it rebuilds the collider for the solver — a pre-existing defect in
    that bridge, not in the query filter, which does exclude triggers. For the solver that volume
    was already solid; the wheels have stopped disagreeing with it.
  * **Unchanged**: the chassis never hits itself, no layer mask is applied, dynamic bodies are
    still drivable, the nearest hit wins, and surface friction still comes from the hit collider.

  New public API in `gizmo-physics-dynamics`: `WheelGroundQuery` (one ray, one nearest surface),
  `WheelGroundHit`, `ColliderListQuery` (the old linear scan, as an implementation) and
  `update_vehicle_with_query`. `PhysicsWorld` implements `WheelGroundQuery`. On a scene both
  implementations can see, they are asserted bit-identical down to the resulting `Velocity`.

  **`character_controller_system` still has this defect and is deliberately not fixed here.** It
  is the twin the scene-query changelog entry named, but it is not the same fix: the KCC wants a
  *capsule sweep* (`cast_shape`) rather than a ray — its three centre-line rays walk through
  anything that misses the centre line — and it is routinely run against `Collider`-only entities
  that never enter a `PhysicsWorld`, including in its own tests. It also does not skip triggers
  today, so a character can stand on one. Follow-up.

- **Rigid joint rows are soft constraints now, parameterised by FREQUENCY.** *Behavioural: every
  joint scene moves. New `JointSolver::rigid_hertz` (default 200 Hz); `0` restores the previous
  Baumgarte behaviour exactly.*

  A joint row with `compliance == 0` used to be solved as a hard equality with a Baumgarte push
  (`β·C/dt`, velocity-clamped) and **no `−impulse_scale·λ` feedback term**. That missing term is
  a measured defect, not a stylistic one — though not for the reason first written down here: a
  hard row does not accumulate its own residual (with `mass_scale = 1, impulse_scale = 0` the
  coefficient on λ in its update is already zero), the memory lives in the Gauss–Seidel coupling
  between the rows of an ill-conditioned chain. What the term buys is a genuine compliance
  proportional to the row's own effective mass. Its absence is what destroyed
  joint warm start at its natural factor of 1.0 — the value the contact solver runs its own warm
  start at — while the identical scene at `compliance = 1e-6` was stable (`docs/FIXPLAN.md`, B4
  commit 5). Rigid rows now take the same Box2D-v3 soft formulation the contact solver uses,
  with ω from a frequency rather than from `√(k/α)`, which is undefined at zero compliance.

  The observable contract is a closed form: **static constraint error = `a/ω²`**, `ω = 2π ·
  min(rigid_hertz, 1/dt)` — 6.2 µm per `g`, and **independent of the mass, the iteration count
  and (below the clamp) the substep rate**. Neither Baumgarte nor a compliance can express any
  of the three. `tests/joint_rigid_stiffness.rs` asserts each one.

  Deliberately NOT the contact solver's numbers: 200 Hz not 30, ζ = 1 not 10. A contact carries
  roughly its own body's weight, a joint up to 400× that, and the naive mirror sags a 1 kg rope
  by 2.8e-4 m and a 16-link chain by 1.8 m.

  **What it costs.** Baumgarte converged to zero error given enough iterations; a spring does
  not. On a 16-link chain with a 200 kg tip the converged floor rises from 11 mm to 39 mm of
  constraint error and no iteration count removes it — though the *shipped* 10-iteration answer
  improves, from 154 mm to 95 mm.

  **One row class is deliberately NOT softened.** A soft row leaves `impulse_scale · v` behind
  and what takes it back is the row's position term, so a row that has none would drift linearly
  and without bound — measured at 7.3° in 40 s on a weld under a sustained 10 rad/s². The only
  such row in the crate is `JointData::Fixed`'s 3-axis angular lock (it passes a literal zero
  error, because a `Fixed` joint carries no reference pose to servo toward), and it stays a hard
  velocity constraint on every path. An offset anchor does not mitigate this and never did:
  rotating a body about a pinned anchor leaves that anchor coincident, so the linear rows see
  nothing. Every other angular row — the slider's quaternion lock, D6 `Locked`, the hinge's axis
  alignment — carries a real error and gets the bounded `a/ω²` droop instead.

  Also changed: `max_correction_speed`/`max_angular_speed` bind at 2.9 cm / 1.65° of error
  instead of 6.9 cm / 4.0°, since the bias rate went from 72 s⁻¹ to 173.7 s⁻¹.
  `compliance_damping_ratio` now governs rigid rows too. `position_bias` keeps two live roles —
  the legacy path selected by `rigid_hertz = 0`, and the hinge/slider servo P-gain, unchanged on
  both paths.

- **`gizmo-core` no longer exposes `crossbeam-queue` or `tracing-subscriber`.** *Breaking for
  anyone who called the asset-handle constructors or used the tracing bridge; nothing
  behavioural.*

  Two seals on a Stage A crate, both impossible after 1.0 because the seal is itself the
  breaking change:

  - `asset::AssetDropQueue` is a new opaque newtype around the concurrent queue that strong
    `Handle`s report their death to — no public constructor, no accessor, no public field.
    `Handle::new` and `Handle::make_strong` take it instead of `Arc<SegQueue<usize>>`, and
    `HandleIdTracker::drop_queue` is private, which also closes the transitive path through
    the public `Handle::tracker`. Because the newtype cannot be constructed from outside the
    crate, those two constructors are effectively in-crate only now.
  - `GizmoTracingLayer` and `logger::init_tracing()` moved behind the new default-OFF
    `tracing-layer` feature (mirrored on the `gizmo-engine` facade). `tracing` itself stays an
    unconditional dependency — 0.1 is frozen and leaves no type in our signatures; it is the
    `Layer` impl, a foreign trait on a public type of ours, that carries the semver cost.

  **Migration:** build handles with `Assets::add`, which mints the id and binds the queue —
  there was never a supported way to obtain the queue anyway, and a handle bound to a
  privately-built one leaks its asset instead of collecting it. For the tracing bridge, add
  `features = ["tracing-layer"]` to your `gizmo-engine` (or `gizmo-core`) dependency;
  `gizmo-studio` does. `gizmo_log!` fills the in-memory buffer either way.

- **`gizmo-physics-core` no longer exposes `arrayvec` — and the earlier claim that it had
  stopped was wrong.** *Breaking only for code that named the by-value iterator type.*

  0.2.0 made the `ArrayVec` storage field of `ContactPoints` private and the changelog recorded
  that accurately, but `<ContactPoints as IntoIterator>::IntoIter` went on reading
  `arrayvec::IntoIter<ContactPoint, 4>` — a 0.7.x type on the default surface of a Stage A
  crate, and an associated type nobody has to write down to be bound by. It is the opaque
  `collision::ContactPointsIter` now (private field; `Iterator`, `DoubleEndedIterator`,
  `ExactSizeIterator` forwarded, `FusedIterator` asserted by us because arrayvec 0.7 omits it),
  re-exported at the crate root beside `ContactPoints`. The by-ref impl already yielded
  `std::slice::Iter` and is unchanged. Both associated types are now pinned by always-on
  `const _` fn-pointer coercions, so a future widening fails the build rather than the review.

  **Migration:** nothing, unless you spelled `arrayvec::IntoIter<ContactPoint, 4>` in a
  signature or a struct field — write `ContactPointsIter` there instead. Iterating, collecting
  and `for` loops are unaffected.

- **`gizmo-scene` no longer exposes `ron` or `web-time`.** *Breaking for anyone who reached
  through them; nothing behavioural.*

  `gizmo-scene` is a Stage A crate — it goes to `1.x`, where 1.0 means no breaking change
  without a 2.0 — so a `0.x` dependency's type on its public surface would have handed that
  dependency the power to force our 2.0. Three seals, all of which are impossible after 1.0
  because the seal is itself the breaking change:

  - `pub use ron;` is gone. It re-exported the parser's *entire* surface as
    `gizmo_scene::ron`, so a `ron` 0.13 broke us whether or not our own types moved.
  - `SceneError::Parse` / `::Serialize` now carry `error::ParseError` / `error::SerializeError`
    — types we own, with private payloads, forwarding `Display` and `Error::source` verbatim
    so a printed error chain is unchanged. The one thing the transparent payload gave you,
    the failure position, comes back as `ParseError::line()` / `::column()`. The two `From`
    impls stay, so `?` on a parser call still lands in the right variant.
  - `SceneSnapshot::timestamp` is private. On `wasm32` that field was a `web_time::Instant`
    on the *default* surface — target-selected, not feature-gated, so no caller could opt
    out. `age() -> std::time::Duration` was already its only reader anywhere in the workspace.

  **Migration:** `ron::from_str::<SceneData>(s)` → `SceneData::from_ron_str(s)`, and
  `ron::ser::to_string_pretty(&scene, …)` → `scene.to_ron_string()`. Unlike a bare parse,
  `from_ron_str` also runs `migrate`, so a string from a newer engine is refused instead of
  silently truncated. Reading `err.position.line` off a parse error → `p.line()` / `p.column()`.
  Reading `snapshot.timestamp` → `snapshot.age()`. The facade's `gizmo::ron` re-export went
  with it; `gizmo::scene::SceneData::from_ron_str` replaces it.

  Separately, the `web-time` pin in the seven crates that use it (`scene`, `core`,
  `physics-rigid`, `ai`, `app`, `editor`, `renderer`) moves `0.2` → `1`. The lock already
  carried `web-time` 1.1.0 by way of `winit`/`egui`/`bevy_platform`, so the old pin was
  forcing a second, duplicate build of a dead major; 0.2.4 is now gone from the lock.

- **`gizmo-physics-rigid` no longer exposes `rustc-hash`.** *Breaking for anyone who read or
  wrote `PhysicsWorld::entity_index_map` as a `HashMap`, or who called `solve_contacts` /
  `solve_joints` directly; nothing behavioural — not one simulated value changes.*

  This was the last thing blocking `gizmo-physics-rigid` from `1.x`, and like the three seals
  above it is impossible after 1.0 because the seal is itself the breaking change. It also
  survived the surface audit that produced those three, for an instructive reason:
  `FxHashMap<u32, usize>` is a type *alias* for `HashMap<u32, usize, FxBuildHasher>`, so the
  foreign hasher rode along on our public surface without anyone ever writing its name — and
  `rustc-hash` 1.x → 2.0 changed precisely that alias, so a `rustc-hash` 3.0 forcing our 2.0 was
  a repeat, not a hypothetical.

  `world::EntityIndexMap` is a new opaque newtype over the handle→row-index map: private field,
  no `Deref`, no `AsRef`, no accessor, and a hand-written `Debug` that prints only the length
  (a derived one would have printed every entry in hash order). Three sites now name it —
  the `PhysicsWorld::entity_index_map` field, `ConstraintSolver::solve_contacts` and
  `JointSolver::solve_joints`. The field stays `pub`: `get`, `contains_key`, `len` and
  `is_empty` mirror the `HashMap` methods exactly, so **the four common reads need no change**.
  Serialization is `transparent`, so `trigger_snapshot`'s JSON is byte-identical.

  **Migration.** Reading — `world.entity_index_map.get(&id)`, `.contains_key(&id)`, `.len()`,
  `.is_empty()` are unchanged, references and all. The rest of the `HashMap` read surface is
  *not* carried over and does need a change: `map[&id]` (no `Index`), `==` between two maps (no
  `PartialEq`), `get_key_value`, `keys`/`values`, `capacity` and `hasher` are all gone. Say so if
  you need one back — every one of them is an additive impl, so it can be restored after 1.0
  without a major. Writing — `insert`, `remove` and `clear` are
  now crate-private; use `add_body`, `remove_body_at`, `sync_bodies` or `clear_bodies`, which is
  what you wanted anyway, since the map has to stay in lockstep with the parallel arrays and a
  stale entry silently points at whichever body now occupies that row. (The field is still `pub`,
  so assigning a whole new map over it compiles — that is not a supported route, it just is not
  something a newtype can prevent without privatising the field.) Iterating — there is no
  iterator, on purpose: hash order is not part of the determinism contract. Iterate
  `PhysicsWorld::entities` (a `Vec`, so it has a defined order) and look each handle up.
  Building one for a bare `solve_joints` / `solve_contacts` call that has no `PhysicsWorld`
  behind it — `let map: EntityIndexMap = pairs.into_iter().collect();` (`FromIterator<(u32,
  usize)>`), which replaces `let map: FxHashMap<u32, usize> = pairs.into_iter().collect();`
  and needs no `rustc-hash` dependency of your own.

- **The joint solver no longer writes into a sleeping mechanism.** *Behavioural for any jointed
  mechanism that falls asleep; bit-identical for everything else.*

  `JointSolver::solve_joints` now skips a joint whose two ends are both inert — a sleeping
  dynamic body, or a static/kinematic one that is not moving. There was previously not a single
  `is_sleeping` reference anywhere in the joint solver: it wrote velocities into sleeping bodies
  that position integration then discarded. `PhysicsWorld` runs its joint-graph wake pass
  immediately before the solve, so any component containing a mover is already awake when the
  gate is evaluated and nothing that should be simulated is skipped
  (`tests/joint_sleep.rs::waking_a_component_is_solved_on_the_same_step_it_wakes` pins that
  ordering). Two user-visible consequences: an embedder calling `solve_joints` without a wake
  pass of its own now gets nothing solved for an all-asleep mechanism, and a joint whose bodies
  fall asleep stops reporting load and can therefore no longer break — which is what already
  happens when a contact island sleeps.

  `state_hash` also mixes the joint array now (endpoint pair, `is_broken`, and the solver's λ
  slots), so a rollback desync in joint state is caught directly instead of only once it has
  bled into velocities. `tests/rollback.rs` gains a 16-link chain with a 200 kg tip — the
  hardest-loaded joint scene in the suite — as a snapshot-completeness probe.

  **Warm start was built, measured, and NOT shipped.** The mechanism works as an accelerator:
  ten warm iterations land far closer to the converged answer than ten cold ones on that chain.
  But at the natural factor of 1.0 — the value the contact solver's own warm start uses — it
  destroys the mechanism, and not only at high mass ratios: a 16-link chain with a *1 kg* tip
  ends up at 17.54 m and 30 m/s against a converged 16.000. The cause is structural. A rigid row
  (`compliance == 0`) has no `−α̃·λ` feedback term, so an under-converged pass integrates the
  Baumgarte residual into λ substep after substep; the identical chain at `compliance = 1e-6`
  is stable at factor 1.0 and better than cold, which is also why the contact solver — TGS-soft
  throughout — can run its own warm start at 1.0. The only working setting was a tuned 0.5 with
  a cliff 1.75× above it, measured on three chain scenes and never on a ragdoll, vehicle or D6,
  so it was reverted rather than shipped behind a public knob defaulting to inert. The
  measurements and the named blocker are in `docs/FIXPLAN.md`; the sequencing is now: give the
  rigid rows the soft reformulation `soft_coefficients` already records as open, then the warm
  start needs no tuned constant at all.

- **Every bounded collider shape now shatters, and the ones that cannot no longer disable the
  entity.** *Behavioural for any non-box `Breakable`.*

  `shatter_entity` only ever read box half-extents and returned early on everything else — but
  all three call sites had already set `Breakable::is_broken`. A sphere, capsule or hull
  breakable that ran out of health therefore spawned no debris, was never despawned, and,
  because every damage path is gated on `!is_broken` and nothing in the engine clears that
  flag, could never be damaged or broken again. It stayed in the scene at zero health,
  permanently inert. The bail-out did not mean "unsupported shape does nothing"; it meant
  "unsupported shape destroys the entity in place".

  Sphere, capsule, convex hull and compound now shatter through the collider's **local
  bounding box**, so a sphere breaks like the cube around it. That is the approximation the
  debris already carried — each Voronoi cell is replaced by a volume-matched sphere whatever
  its real geometry — so the bound is not the weak link. `Plane` (an infinite half-space,
  whose AABB is a ±10 km cube that would have shattered the floor into kilometre-wide
  boulders) and `TriMesh` (static and concave, which convex debris cannot represent) still do
  not shatter; `shatter_entity` reports that to its callers, which now latch `is_broken` only
  on a real break, leaving such a body damageable instead of frozen.

  **The box path is unchanged, and that was measured rather than argued:** the debris field of
  a 0.5 m box is pinned bit-for-bit in `tests/breakable_shatter.rs`, and those numbers were
  read off the pre-fix build. Running the new test file against pre-fix `system.rs` turns five
  of its six tests red and leaves exactly that one green.

- **`gizmo-ui`'s `Style` no longer holds a `taffy::Style`.** *Breaking for `gizmo-ui`, which is
  marked experimental.*

  The component is now a plain `Copy` POD built on a crate-owned `Val { Auto, Px, Percent }`,
  and taffy is reached only inside `UiContext` at layout time. That deletes both
  `unsafe impl Send/Sync` — the component derives them now — whose soundness had rested on
  taffy's `calc` feature staying off, and closes the `pub use taffy::style::*` /
  `pub use taffy::geometry::*` leak, so no taffy type appears in a public signature, field or
  re-export any more. Every taffy field the new type does not model is named in its docs, the
  CSS Grid family included, so the omissions are stated rather than silent.

- **Debris patterns differ per object.** *Behavioural (visual) for anything with `Breakable`.*

  `shatter_entity` seeded the Voronoi cut with a literal `42`, so every object in a scene broke
  into the identical pattern. The seed is now derived from the entity's ECS id through a
  SplitMix64 finalizer.

  Deliberately **not** mixed with a frame counter, though the plan called for one: the engine
  has no rollback-safe counter to use — `PhysicsWorld` carries no tick, neither snapshot
  restores one, and `Time::frame_count` counts wall-clock-driven render frames. Any of them
  would make a rolled-back-and-resimulated break produce different debris than the original.
  Nothing is lost by leaving it out, since `is_broken` latches on the first shatter and the seed
  therefore never has to tell two occasions apart, only two entities.

- **The Stage A crates' public documentation is in English.** *Documentation only — no
  behavioural change.*

  `gizmo-core`, `gizmo` (the facade), `gizmo-physics-core`, `gizmo-math`, `gizmo-ai`,
  `gizmo-audio`, `gizmo-app` and `gizmo-scene` had 1286 Turkish `///` / `//!` lines between
  them; 8 remain, of which 7 are false positives of the detector (Plücker, Möller–Trumbore, and
  a line of English *about* Turkish casing) and the eighth is a doc quoting a Turkish log format
  string that a test asserts on. Translated sentence for sentence, with hedges left as hedges
  and emphasis left where it was — the same standard `docs/ENGINE.md` was held to. No
  intra-doc link broke: the rustdoc warning count is unchanged at 71.

  Comments inside doc examples were translated too, including the assertions that quote the
  messages they check. Plain `//` inline comments are still Turkish across the workspace — a
  larger surface, tracked separately.

- **Every doc example now compiles and runs.** *Documentation only — no behavioural change.*

  The workspace had 30 `​```ignore` fences, i.e. 31 doc-tests that rustdoc collected and then
  skipped. There are now **zero**: `cargo test --workspace --doc` goes from 17 passing / 31
  ignored to **45 passing / 0 ignored**. None of them needed `no_run` and none turned out to be
  irreducible pseudo-code, so all 30 became real tests — and they assert the documented
  contract rather than merely linking.

  Un-ignoring them surfaced defects the fences had been hiding, all now fixed:
  `World::spawn_bundle`'s example used `MeshBundle` / `Material::pbr` / `Color::BLUE`, none of
  which `gizmo-core` can even name; a doc comment in `component_ops.rs` was attached to the
  wrong function (it documented `query_entity_mut` while sitting on `insert_batch`, whose own
  summary was stranded at the bottom of the block); `web_profile.rs`'s module blurb was written
  with `///` and so documented the next item instead, and its example passed a `bool` where
  `with_shadows` takes a `ShadowQuality`; `gizmo-renderer`'s crate docs described the frustum
  matrix as `view * projection` when `camera.rs` builds `projection * view`; and
  `resource_scope`'s example could not compile at all, since its turbofish supplied two of
  three generic arguments and the third is an unnameable closure type.

- **The contact solver's soft-constraint penalty term no longer carries a mass factor.**
  *Behavioural only for `block_solver = false`; the default path never reaches this line.*

  `impulse_scale·λ` relaxes the accumulated impulse — it is not a velocity error to be
  converted into one — so it belongs outside the effective-mass division, as in Box2D v3's
  `-normalMass·massScale·(vn + bias) − impulseScale·λ`. It had been moved inside, making the
  update `λ_{n+1} = λ_n·(1 − impulse_scale/k_n) + …`, whose factor leaves the unit disc once
  `m_eff > 2/impulse_scale` (≈34.6 at the shipped `hertz = 30`, `ζ = 10`).

  Contacts never blew up the way the joint rows did — `max(0.0)` truncates the negative half of
  every cycle — so the symptom was quieter: penetration recovery stopped being mass-invariant,
  which is precisely what a constraint parameterised by hertz and damping must be. A box
  resting in 0.2 m of penetration finished at `1 kg 0.4733 · 100 kg 0.4092 · 300 kg 0.4084 ·
  1000 kg 0.4872` — 0.06 m of spread, and not even monotonic. Undivided it is 0.471068 at every
  mass from 1 kg to 5000.

  This reverses a change that had been landed as a bug fix with an arithmetic test showing only
  that the two orderings *differ*, never which one is right. That test is replaced by one
  asserting the property that decides it, plus a recursion test that exhibits the divergence
  and shows the clamp containing it. Determinism is unchanged (`A462C9EB8A09D5CA`) because the
  block solver, on by default, discards `impulse_scale` outright — asserted by a test so the
  scope claim cannot rot.

- **`NavMeshConfig::agent_radius` now erodes the walkable area.** *Behavioural for every
  navmesh built with a non-zero radius, i.e. the default.*

  The voxeliser computed a `ceil(radius / cell_size)` margin and used it only to widen the
  loop bounds — `blocked.insert` stayed gated on the obstacle's real AABB, so the setting
  produced no clearance at all and polygons ran right up to the wall. Each obstacle's blocked
  cells are now grown by that margin, so an agent that stays inside polygon interiors keeps
  its body clear. Clearance is quantised upwards to whole cells: at least the radius, up to
  one cell more.

  The floor-height sampling band moves outward with it rather than being swallowed by the new
  skirt. That band is the only writer of `walkable_y`, and blocking it in place drops every
  polygon to the `0.0` fallback — measured on that variant, not assumed. It keeps its old
  width and now sits just outside the skirt, so polygons near an obstacle still take their Y
  from its top surface.

  The three pre-existing navmesh build tests pass unchanged: they assert structure, not
  polygon coordinates, so nothing needed re-blessing. Three tests were added; the erosion one
  fails on the old build.

- **A floating-base articulated tree feels gravity.** *Behavioural for
  `ArticulatedTree { is_fixed_base: false }`, behind `experimental-multibody`.*

  In pass 3 of the ABA the root's parent acceleration is where gravity enters, as the
  fictitious `a_grav = (0, -gravity)`. The floating-base branch used `base_acceleration`
  *instead of* that term rather than in addition to it, so the `gravity` argument was accepted
  and discarded for the whole tree: with the default zero base acceleration a pendulum hung in
  mid-air at `q̈ = 0`. Both branches now share one formula — gravity, plus whatever base
  acceleration the caller prescribed — so a base at rest gives exactly the fixed-base answer,
  and a base falling at g (`base_acceleration = (0, +g)`) gives the weightless one.

  Fed a non-zero base acceleration the old branch did worse than drop gravity: it inverted the
  response. The free-fall input above produced `+4.9049997` where the correct answer is `0`,
  the exact negation of the `-4.905` fall. Nothing in the workspace sets `is_fixed_base = false`
  — every test and every default is fixed-base — which is why this survived property testing.

- **`glam` 0.29 → 0.32, `bevy_reflect` 0.15 → 0.19.** *No behavioural change — see below.*

  `glam` is the one deliberate permanent public dependency, so its major version is part of
  the 1.0 promise: shipping 1.0 on 0.29 would have made the upgrade a 2.0-level break for
  every downstream crate. It was three majors behind.

  The blocker was real but narrower than recorded: nothing in the workspace pinned 0.29
  except `gizmo-math`'s own manifest. What broke was the default-off `reflect` feature —
  `bevy_reflect 0.15` implements `Reflect` for `glam 0.29`'s types, so with the engine on
  0.32 those impls no longer applied. `bevy_reflect 0.16` is on glam 0.29 as well; 0.19 is
  the first release on 0.32, which is why the jump is four minors.

  The physics did not move: `state_hash` is unchanged at `EF6E4AC3644BF3BA` and every
  committed value in `tests/golden_state.rs` holds without re-blessing. That is worth
  stating explicitly — a maths-library major bump is exactly where silent numerical drift
  would hide, and the golden fixtures exist to answer that question rather than assume it.

  Benchmark-only follow-on: `bevy_math` / `bevy_picking` / `bevy_mesh` dev-dependencies moved
  to 0.19 too, so `glam` now resolves to a single version across the whole graph. Their APIs
  shifted — `CubicSegment::new_bezier` split off `new_bezier_easing`, `VectorSpace` gained a
  `Scalar` associated type, `ray_mesh_intersection` takes `Affine3A` plus a `uvs` argument,
  and `bevy_reflect`'s `clone_dynamic` became `to_dynamic_map` / `to_dynamic_list` /
  `to_dynamic_struct` with `Map` / `List` / `Struct` moved out of the crate root.


- **`compliance` is now an inverse stiffness.** *Behavioural for every joint with
  `compliance > 0` — ragdoll limits, elastic ropes, soft D6 locks.*

  The field is public, persisted, and documented as "0 = hard stop; larger = a soft, springy
  limit that gives under load". It did not behave like one. The implementation added
  `compliance / dt²` to the row's effective mass (CFM regularisation) and stopped there — but
  enlarging `k` only shrinks each iteration's step, so the sequential-impulse series still
  converges to the RIGID solution. All the observed softness came from `iterations` being
  finite. `compliance` was a relaxation factor for the solver loop, and doubling the
  iteration count halved its effect: the same rope stretched 0.0194 m at 5 iterations and
  0.0096 m at 10.

  Joints now use the same soft-constraint formulation the contact solver has always used
  (`bias_rate` / `mass_scale` / `impulse_scale`, Box2D v3), with each row's frequency derived
  from its compliance and effective mass as `ω = √(k/α)`. The result obeys Hooke's law:
  hanging 1 kg from a rope with `compliance = 0.03` settles `0.03 · 1 · 9.81 = 0.294 m` past
  its rest length, measured within 0.2% across two orders of magnitude of compliance and one
  of mass, and identical at 5, 10, 20 and 40 iterations.

  `compliance == 0` keeps the original rigid path unchanged, so nothing that did not opt into
  softness moves. `JointSolver` gains `compliance_damping_ratio` (default 1.0, critically
  damped) for the soft rows.

  If you tuned a ragdoll or a rope against the old numbers, re-tune: the value is now a
  physical spring constant rather than a solver artefact, and it no longer drifts when you
  change `iterations`.

- **`break_force` / `break_torque` now measure the joint's net reaction.** *Behavioural —
  finite thresholds already calibrated against the old numbers will need re-tuning.*

  Each joint type used to run its own break check from **inside** the solver's iteration
  loop, comparing `Σ|λᵢ|` — the L1 sum of its rows' impulse magnitudes — against the
  threshold. Summing magnitudes of rows that are not collinear does not give the force the
  joint carries. A weld's three linear rows are the world X/Y/Z axes, so the same 9.81 N
  load reported 9.81 N when gravity pointed down one axis and 17 N when it pointed
  diagonally: the reported force depended on the arbitrary orientation of the load relative
  to the world axes, and nothing else. On a ball-socket, whose cone/twist/swing rows are not
  even orthogonal, there was no bound on the overstatement.

  There is now one check, once per solver pass, against `‖Σ λᵢ·nᵢ‖ / dt` — the magnitude of
  the net impulse the joint actually applied. Three further consequences:

  - `Joint::check_break` was public API with **zero callers**. It is now the one code path.
  - A `Fixed` joint whose anchors were exactly coincident skipped its linear break check
    entirely, because the whole linear block sat behind an `err_len >= 1e-4` gate.
  - Slider suspension springs and hinge torsional springs carry real load and were invisible
    to the break check — a "breakable" shock absorber could hold any load forever. They now
    report into the same total. Motors and D6 drives deliberately do **not**: they are
    actuators, not external load.

  A joint that breaks now does so at the end of the pass rather than mid-iteration, so it
  transfers one extra step's worth of impulse before letting go. `world.joint_solver
  .iterations` no longer participates in the calculation at all.

- **`UiPlugin` and `TransformPlugin` now register on the per-frame schedule.** Layout,
  hit-testing and transform propagation are read once per rendered frame; running them
  `0..N` times in the fixed loop was both wasted work and, with vsync off, a hover that
  registered on roughly one frame in ten.

  Moving transform propagation also turns an intention into a guarantee. `PhysicsPlugin`
  labels its step `physics_step` with a comment saying transform systems "can order
  themselves after it", but no such edge was ever wired. The update schedule runs after
  every fixed step of the frame, so "transforms propagate after physics" is now structural —
  and it happens after the per-frame update systems too, which is what a camera moved by
  `FpsLookSystem` needs.

- **The headless runtime has a fixed timestep.** It used to run its single schedule once per
  loop iteration with the real elapsed `dt`; with the loop's 1 ms sleep that is roughly a
  thousand ticks a second, so a server registering `PhysicsPlugin` stepped physics ~1000
  times per second while the same plugin in the windowed runtime stepped at 60 Hz. Both
  runtimes now use the same sequencing, so a plugin behaves the same in either. Simulation
  determinism was never at risk — `PhysicsWorld::step` substeps internally at 240 Hz — but
  the cadence and the wasted work were real.

### Fixed

- **Scripting: script execution order was randomised per process.** `ScriptEngine::loaded_scripts`
  was a `std::collections::HashMap`, whose `RandomState` is seeded per process, so `update` ran
  scripts in a different order on every run. Two scripts touching the same entity therefore resolved
  in an order the allocator chose — under an engine whose headline contract is same-platform
  bit-identical replay. It is a `BTreeMap` now, so the order is a property of the scripts' paths.
- **Scripting: sixteen commands were accepted from Lua and silently discarded.** Thirteen scene,
  dialogue, race and camera variants were matched by an arm whose body was empty and whose comment
  said they would "already appear in `unhandled`" — they could not, because that arm consumed them
  before the catch-all could see them. The three vehicle commands had empty bodies of their own.
  All sixteen now fall through and are returned to the host, which is what the comment always
  claimed. Applying the vehicle ones needs `VehicleController` from `gizmo-physics-dynamics`, which
  this crate deliberately does not depend on; the host that flushes them does.
- **Scripting: one script's runtime error cancelled every script after it.** The update loop
  propagated the first `Err` with `?`, so a single throwing script silently stopped the rest for
  that frame — and now that the order is stable, "the rest" is a stable and therefore reliably
  silent set. Failures are collected and reported together; a broken script loses its own frame and
  nobody else's.

- **Cascaded shadow maps: texel snapping did not stabilise anything, and an overhead sun produced
  NaN.** Two defects in `directional_cascade_view_projs`, both found by measuring rather than
  reading. The snap worked on an **AABB of the frustum-slice corners in light space**, whose extent
  changes as the camera turns — so the texel size changed every frame and the grid moved out from
  under the snap — and it was expressed in a light basis rebuilt per cascade around a
  camera-following centre, so the grid translated with the camera as well. Measured on a static
  world point: its sub-texel phase changed on every frame (`.188`, `.872`, `.554`, `.234`, …) and
  it moved in fractional steps (−2.3162, −2.3179, …), which is shadow edges crawling. The fit is
  now a bounding **sphere** (rotation-invariant, so the texel size is constant) in a single
  world-fixed light basis; the same measurement now shows a constant phase and whole-texel steps.
  Separately, `Mat4::look_at_rh` was given `Vec3::Y` as its up vector unconditionally, so a light
  direction of `(0, -1, 0)` — noon — made the basis degenerate and produced a cascade matrix of NaN
  end to end. Both are pinned by tests in `csm.rs`, together with a third that pins the agreement
  between the two halves of cascade selection — the split comparison lives in the shader and the
  fit lives in Rust, and a fragment landing outside its own cascade does not error, it silently
  reads as fully lit. The sphere fit costs resolution and the figure is recorded next to it:
  texels grow **1.44-1.52x** (4.3 mm/texel on the nearest cascade, 59 mm on the farthest), which
  is the right way round — a crawling edge is far more visible than a texel half again as wide.
- **Full anisotropy read back as none whenever subsurface was above 0.16.** The three PBR extras
  ride in one `f32` as three-digit decimal fields, and nine digits do not fit: an `f32` is exact on
  integers only to 2^24 = 16 777 216. Past that the step exceeds 1, so anisotropy's clamped 999
  rounded to 1000 and **carried into the clear-coat field** — anisotropy 0.0 plus a phantom
  clear-coat, and with clear-coat also at its endpoint the carry reached subsurface. That is the
  exact overflow the existing `.min()` clamps and their regression test were written to stop; f32
  rounding reintroduced it higher up the range, where the test — which only ever tried subsurface
  0 — was not looking. The fields are two digits now: packed values top out at 999 999, seventeen
  times under the limit, exact for every combination, at the 1 % resolution subsurface always had.
- **The G-buffer's albedo target was linear 8-bit, so dark materials collapsed together.** Linear
  `Rgba8Unorm` spends its codes where the eye has least: the perceptual range 0–32/255 gets **4
  codes** against an sRGB target's 32, and the first linear code already sits at a perceptual
  12.7/255. Measured through the real pipeline, albedo 0.004 and 0.0045 rendered **byte-identically**
  — the same material as far as the renderer was concerned. The target is `Rgba8UnormSrgb` now:
  same four bytes, hardware transfer function on write and read, alpha (metallic) untouched.
- **Subsurface and anisotropy were not separable where they share a G-buffer channel.** `.w` of the
  world-position target carries subsurface in its integer part and anisotropy in its fraction, and
  the pack omitted the `floor` — so unless `100 · subsurface` happened to be an integer, subsurface's
  own fraction landed in anisotropy's slot. Not noise but inversion: subsurface 0.234 with
  anisotropy **0** decoded as **0.82**, and with anisotropy **1** as **0**. A material with no
  anisotropy rendered as though it were fully anisotropic.
- **Three shaders read the world-position G-buffer without putting it back into world space** —
  TAA's reprojection, SSAO's kernel projection and distance comparisons, and SSGI's temporal
  reprojection. All three bound that target as `t_position` rather than `t_world_position`, so none
  was among the readers the camera-relative change updated. The binding is now called
  `t_position_rel_camera` in every shader that takes it, so the convention is in the name and the
  next change to it can be found by grep rather than by luck.
  Introduced by the camera-relative change above and caught by a new convergence test rather than by
  eye: `taa.wgsl` binds that target as `t_position`, not `t_world_position`, so it was not among the
  readers the change updated. The history was sampled from wherever the camera stood relative to the
  origin, never matched, and the neighbourhood clamp dragged it back to the jittered current frame
  every frame — a completely still scene swung **33–35/255** between frames, against 18 with the
  reprojection correct and **0** with TAA switched off.
- **The G-buffer held absolute world positions in half floats, so rendering degraded with distance
  from the world origin.** f16 quantises to 6 cm at 100 m, 50 cm at 1 km and a full metre at 2 km,
  against a nearest-cascade shadow texel of 4.3 mm — a city-sized level sampled its shadows, view
  vector and height fog from a position rounded to the nearest half-metre. Measured: translating an
  entire scene 2 km from the origin changed **9.7 %** of the frame. The target cannot be widened
  (the four attachments share a 32-byte-per-sample budget and are at 28), but the budget is about
  the bytes, not what goes in them: the position is stored **relative to the camera** now and every
  reader adds it back, which keeps the same eight bytes and puts the values at view scale, where
  f16 is good to centimetres anywhere in the world. No uniform changed — the decal pass folds the
  camera translation into its inverse-model matrix instead.
- **Point-light shadow bias grew as the square of the distance from the light.** The cube lookup
  compares a *perspective* depth, whose derivative falls off as 1/d², so the fixed `0.0005` NDC
  bias was 5 mm a metre from the light, 50 cm at the edge of a 10 m light, **1.99 m** at the edge
  of a 20 m one and **12.5 m** at the edge of a 50 m one — surfaces out near a large light's range
  received no shadow at all, because the comparison sat metres past every caster. Now expressed in
  metres and converted with the local derivative, using the same constant as the cascade path:
  it is the same physical question and one engine should not answer it two ways. (Point shadows
  are off by default, so this changes nothing until `point_shadows_enabled` is set.)
- **Two more shadow paths still carried a raw NDC bias, and widening the caster reach quadrupled
  what it meant.** `baked_lit.wgsl` — the path the flagship city is drawn with — and
  `volumetric.wgsl` both sampled the cascades with a flat `0.0015`. Raising `CASTER_REACH` from
  60 m to 500 m took the projection's depth range from ~105 m to ~545 m, and with it that bias
  from **0.16 m of peter-panning to 0.82 m**. Both now express it in metres and convert with the
  cascade matrix's z gradient, restoring what the constant was worth at the range it was chosen
  under. All four shadow-sampling paths are on the same footing.
- **Tall shadow casters stopped casting as the sun climbed.** The cascade projection reserved 60 m
  of depth in front of its slice, so a caster rising above a receiver was clipped by the shadow
  projection's near plane and never reached the map — measured at **65 m with the sun 75° up**,
  90 m at 45°, 188 m at a low 20°. A building losing its shadow at noon is exactly backwards. The
  reserve is now a named `CASTER_REACH` of 500 m, which an orthographic projection can afford:
  shadow depth is linear, and `Depth32Float` over a kilometre still resolves a tenth of a
  millimetre. **The shaders' depth bias moved to metres in the same change and for the same
  reason** — it was an NDC constant, so it meant a different world distance in every cascade and
  would have grown from 4.2 cm to 22 cm of peter-panning as the range widened. It is now converted
  with the cascade matrix's own z gradient, exactly as the normal offset already used its x
  gradient.
- **Skeletal animation is advanced by the engine now.** `animation_update_system` and
  `animation_state_machine_update_system` existed in `gizmo-renderer` and nothing ever called
  them: `current_time += dt · speed` appeared nowhere else in the workspace, no schedule, plugin,
  app or demo invoked either, and `collect_draw_items` meanwhile read `Skeleton` for its skinning
  matrices every frame. A skinned mesh therefore rendered its bind pose for ever. `default_render_pass`
  now calls both, guarded by a golden render test that fails if the call is removed. The reason
  they were never scheduled is almost certainly their signature: both need a `wgpu::Queue` to
  upload skin matrices, which no ordinary system has.
- **`ParticleEmitter` entities emit.** The rest of the particle path was already wired —
  `default_render_pass` ran `update_params` and `compute_pass`, `passes/forward` drew the result —
  but the step that reads emitters and spawns from them lived only in `gizmo-studio`, so the engine
  stepped and drew a particle set that no scene ever populated. Now `systems::render::spawn_from_emitters`,
  called from the pass. Its jitter is a private seeded xorshift rather than `rand`, so replays
  reproduce their particles as exactly as their physics and the facade gains no dependency.
- **`LodGroup` is honoured by the engine's own render pass.** `collect_draw_items` consults it in
  both its component and asset-handle queries, with `gizmo-studio`'s semantics: the group overrides
  the entity's `Mesh`, and a distance past the last level culls rather than falling back to the
  coarsest. Previously only studio's pipeline looked, so a scene carrying three detail levels drew
  all three at every distance.

- **The hard brightness step at the end of the shadow cascades.** Past `SHADOW_DISTANCE`
  (100 m) there is no cascade to sample, so the shadow term snapped to "fully lit". With the
  baked-lit path flooring a shadowed fragment at `1 − 0.45 = 0.55`, crossing that boundary was
  a **1.82× brightness jump** — a bright band across the world, a couple of degrees below the
  horizon from a chase camera, with no distance falloff anywhere before it.

  The term now fades to unshadowed over the last `SHADOW_FADE_FRACTION` (15%) of the covered
  range instead of stepping, in both `baked_lit.wgsl` and `deferred_lighting.wgsl`. The maths
  lives in `csm::shadow_distance_fade` so it can be tested without a GPU, and the shader
  copies are pinned to the same constant. Cost: one `smoothstep` and one `mix` per shadowed
  fragment, no memory. The alternative — pushing `SHADOW_DISTANCE` out past anything the
  camera can see — spreads the same 4 × 3072² texels over a longer range and blurs exactly the
  near-camera contact shadows the cap exists to keep crisp.

  *Behavioural:* a fully shadowed fragment between 85 m and 100 m is now lighter than it was.
  That is the fix, not a side effect.

- **`baked_lit.wgsl` measured cascade depth radially.** It used `length(world_pos − camera_pos)`
  where `cascade_splits` and `select_cascade` are both defined along the camera's forward axis,
  as `deferred_lighting.wgsl` already had it. Radial distance overstates the depth of anything
  off-axis, so the shader picked a too-far cascade at the screen edges and put the end of the
  shadow range on a sphere rather than a plane — which would also have made the new fade band
  bend away from the cascade boundary it is supposed to hide.

## [0.9.0] — 2026-08-04

A correctness and honesty release. It carries no new features: it closes two paths to
undefined behaviour, one determinism hole, and the reason the facade only ever compiled
in a single configuration — all found by an external audit
([`docs/AUDIT-2026-08.md`](docs/AUDIT-2026-08.md)), and all with the evidence written
down rather than summarised.

**It is a minor bump rather than a patch because three public signatures changed.** Two
of them changed because their previous shape was the bug: a fracture API seeded from
thread-local entropy cannot be reproduced, and a `&self` method that mutates a Lua VM
cannot be `Sync`. Keeping the old signatures would have meant keeping the defects.

Upgrading from `0.8.0`:

- `generate_fracture_chunks(..)` takes a trailing `seed: u64`. Pass anything
  reproducible — an entity id, a frame counter — not `rand::random()`.
- `ScriptEngine::has_function` and `::run_entity_update` take `&mut self`. Callers
  reaching them through a `World` resource need `ResMut`, not `Res`.
- `gizmo_app::headless::App` and `gizmo_app::windowed::App` now coexist. `gizmo_app::App`
  still resolves to the windowed runtime when it is compiled in, so most code is
  unaffected; `headless::App::add_plugin` is unavailable when both are present.
- Several facade items are now behind the feature that actually provides them. A default
  build is unchanged; a `--no-default-features` build now compiles at all, which it
  previously did not.
- The library is now genuinely named `gizmo`. Previously the package was `gizmo-engine`
  with no `[lib] name`, so the real path was `gizmo_engine::` — and `use gizmo::prelude::*`,
  which is what the README, the crate docs and every example show, only compiled for
  someone who renamed the dependency in their own manifest. Copying the quickstart after
  `cargo add gizmo-engine` failed on line one. If you were using `gizmo_engine::` paths
  directly, either switch them to `gizmo::` or rename in your manifest
  (`gizmo_engine = { package = "gizmo-engine", version = "0.9" }`).

### Fixed — soundness

- **`unsafe impl Sync for ScriptEngine` was unsound and published.** mlua's `send`
  feature makes `Lua` `Send`; it never makes it `Sync`, because the `lua_State` is
  mutated through `&Lua`. `has_function` and `run_entity_update` did exactly that
  behind `&self`, and `ScriptEngine` is stored as a `World` resource — so two
  systems holding a shared reference could race on the interpreter. Both methods
  now take `&mut self`, which makes concurrent VM access unrepresentable rather
  than merely discouraged. **Breaking** for direct callers; there were none outside
  the crate.
- **`World::query_entity_mut` skipped its aliasing check.** Every other query entry
  point runs `check_aliasing` first; this one did not, so
  `query_entity_mut::<(Mut<T>, Mut<T>)>(id)` was safe code that handed out two live
  `&mut T` to the same row — undefined behaviour with no panic and no compile error.
  It now panics like the other paths, as does `query_entity` for symmetry.

### Fixed — animation

- **`Track::sample` panicked on a single-keyframe track with a `NaN`.** `idx.clamp(1, len - 1)`
  becomes `0.clamp(1, 0)` when the track holds one keyframe, and `Ord::clamp` asserts
  `min <= max`. It is reachable because a `NaN` — in the sampled time or in the track's own
  timestamps — makes both of `sample`'s early-return comparisons false, so control falls
  through to the clamp. The inline comment above that line described the clamp as the NaN
  guard; it was the thing that panicked.

  `Track::new` rejects non-finite timestamps, but `Track`'s fields are public, so a
  hand-built or deserialized track bypasses it. Found while documenting the crate for D4.

### Fixed — sleeping

- **Waking now travels a jointed mechanism in one step.** A sleeping body does not integrate,
  so a joint pulling on one has its correction silently swallowed and the mechanism looks
  broken. The wake propagation existed, but as a single pass over `world.joints` in array
  order: disturbing the deep end of a 12-link chain woke only 5 links in one step — one per
  substep — while the seven above kept absorbing joint corrections they never integrated, so
  the chain behaved as if pinned partway down.

  Physically this is not a subtlety: an inextensible chain loads every link the instant the
  bottom one is disturbed. Contacts have had the right answer all along — `island.rs`
  union-finds manifolds so a whole pile wakes together — but joints were never part of island
  construction. Wake propagation now runs over the joint-connected COMPONENT: one mover
  anywhere in it wakes all of it, and a component with no mover is left alone. Cost scales
  with the joint count, not the body count.

### Fixed — rollback

- **`WorldSnapshot` now carries `PhysicsWorld::weather`.** Same omission as the joint state
  below, one field further along.

  The rigid pipeline never reads `weather`, which is why it was easy to leave out — but the
  vehicle tyre model scales its friction-circle limit from it, and it cannot be recomputed
  from transforms or velocities. Gameplay switching weather inside a rollback window therefore
  left the re-simulation running vehicles under the grip of a weather it had already rolled
  back past, invisibly: `state_hash` covers only transform, velocity and sleep state.

  Found by applying the inclusion rule written on `WorldSnapshot` when the joint state was
  added — the criterion is derivability, not size.

### Fixed — rollback

- **`WorldSnapshot` now carries joint state.** Rollback could not un-break a joint.

  `Joint::is_broken` is a one-way latch — nothing outside scene load ever sets it back to
  `false` — and `joints` was not in the snapshot at all. A joint that snapped inside a
  rollback window stayed snapped through the restore, so the re-simulation ran without a
  joint the continuous simulation still had, permanently. The same applied to
  `initial_relative_rotation`, the reference pose latched on a joint's first solve, against
  which every cone/twist/swing limit is measured: a stale one silently redefines the joint's
  rest pose.

  Neither is visible to `state_hash`, which hashes only transform/velocity/sleep — so the
  desync stayed invisible until it bled into velocities. `tests/rollback.rs` gains two cases
  that fail on the old code, using a rope that goes taut (and breaks) at tick 38, inside a
  snapshot window opened at 20.

  The criterion for what belongs in `WorldSnapshot` is not size but derivability: anything
  that cannot be recomputed from `transforms`/`velocities` has to be in it, and its absence
  cannot be caught by the hash. That rule is now written on the type.

### Fixed — determinism

- **`generate_fracture_chunks` seeded itself from thread-local entropy**, so
  identical inputs produced different chunk geometry, masses and spins. Any scene
  that fractured diverged between replays and desynced under rollback. It now takes
  an explicit `seed: u64`. **Breaking**: the parameter is required, because keeping
  the old signature would mean keeping the bug. The ECS fracture path
  (`shatter_entity`) was already deterministic and is unaffected.

### Fixed — feature composition

- **`gizmo-engine` compiled in exactly one configuration.** Its own advertised
  `headless` feature failed with 37 errors, and `--no-default-features` plus every
  single-feature build failed too — so the README's headless-server story was dead
  code. The facade's modules are now gated on what they actually use.
- **`gizmo-physics-core` is now a mandatory dependency of the facade.** It defines
  `Transform`, `GlobalTransform` and `Collider`, so gating it behind `physics` also
  broke `--features render` and `--features audio`: nothing can be drawn or
  spatialised without a transform. `physics` now gates the *simulation*
  (`gizmo-physics-rigid`), which is the honest split.
- **`gizmo-app`'s `window` feature was non-additive** — enabling it *deleted*
  `headless::App`. Since Cargo unifies features across the whole graph, an unrelated
  dependency turning `window` on could silently swap a simulation server's `App`
  type out from under it. Both runtimes now coexist and are reachable by path; the
  root re-export still prefers the windowed one, so existing code is unaffected.
  `headless::App::add_plugin` is unavailable when both are compiled in, because
  `Plugin::build` is typed against the root `App`.
- A `feature-powerset` CI job (`cargo hack --depth 2`) now covers both entry crates.

### Added — supply chain and process

- `deny.toml` and a `cargo deny` CI job covering advisories, licences, sources and
  duplicate versions. Every exception carries a written justification. The first run
  fixed one advisory (`crossbeam-epoch` → 0.9.20) and documented five, including
  `bincode 1.x`, which is a direct dependency of `gizmo-net` and is tracked for
  migration.
- MPL-2.0 (via `rodio` → `symphonia`, on the default `audio` feature) is now
  disclosed explicitly rather than sitting unremarked under a flat "MIT OR
  Apache-2.0".
- `CONTRIBUTING.md`, `SECURITY.md`, `.github/dependabot.yml`.
- `docs/AUDIT-2026-08.md` — an external review with every finding pinned to
  `file:line` — and `docs/FIXPLAN.md`, which tracks the work it opened.

### Fixed — rendering

- **Six point-light shadow passes were recorded every frame into a cubemap nothing
  sampled.** `Renderer::point_shadows_enabled` defaults to false and
  `deferred_lighting.wgsl` already gated its lookup on the uniform written from that same
  bool, but `record_shadow_passes` did not — so a lit batch spent twelve of its
  twenty-three draws filling a 1024×1024×6 depth cubemap for nothing. Both sides now read
  the one flag. A golden-image test renders the scene with it on and off and demands
  byte-identical frames, which is both the claim (the skipped work was unobserved) and the
  guard against gating a pass the shader really does sample.

### Fixed — other

- The two golden-image GPU tests are serialised behind a mutex. Each requested its
  own wgpu device, and `cargo test` runs a binary's tests in parallel — concurrent
  device creation surfaced as an intermittent `SIGSEGV` inside the driver that took
  down the whole workspace run.
- `car_demo` and `wind_tunnel` loaded models from absolute paths into the original
  author's home directory and unwrapped the result, so the demo the README tells
  people to run panicked for everyone else. Optional assets now resolve through
  `demo::assets` and fall back to procedural geometry.
- README feature claims corrected: there is no Sweep-and-Prune broadphase (it is a
  dynamic AABB tree, and single-threaded), no `gizmo-physics` crate, no mimalloc in
  `gizmo-core`, and no Doppler in `gizmo-audio`. Determinism — the one property here
  with no equivalent in Rapier or Avian — is now stated, having previously gone
  unmentioned.

### Added

- **Ergonomics (DX).** `Prefab` — a define-once / spawn-many blueprint (mesh +
  material + optional `RigidBodyBundle`) with `spawn` / `spawn_at` /
  `spawn_with_mass` + per-instance `with_pbr`. `AutoBoxCollider` — derive a box
  collider from an entity's `Transform.scale` so the size is authored once
  (opt-in marker + a synchronous `Prefab` path). Auto-despawn lifetime
  components (`DespawnAfter` / `DespawnBelowY` + `LifetimePlugin`), `FpsLook`
  mouse-look camera controller, `World::despawn_all_with::<C>()` bulk despawn.
- **Tooling.** Broad unit-test sweep (~1376 tests across the workspace);
  structured `tracing` logging (instrument spans + fields) across the value
  crates, with silent error-swallows promoted to `warn!` / `error!`.

### Changed

- **Docs.** Consolidated 12 planning / fix-plan documents (roadmap, releasing,
  determinism, migration, architecture, and the finished FIX-PLANs) into a
  single [`docs/ENGINE.md`](docs/ENGINE.md); `README` / `CHANGELOG` /
  `demo-web/README` stay standalone.

### Fixed

- **Physics — resting-stack stability.** A settled box stack that spontaneously
  gained energy and blew up (lateral buckling) is fixed by a manifold **block
  solver** (coplanar normals solved jointly + Tikhonov regularization) plus
  **full warm-start** (`warm_start_factor` 0.85 → 1.0) — stable to N≤32 (was
  ~N≤16); N≥48 towers remain open. See [`docs/ENGINE.md`](docs/ENGINE.md) §7.
- **Rendering — 6 latent bugs.** World tangent (plain model 3×3, not
  inverse-transpose); PBR param-packing overflow at 1.0; ECS query
  `get` / `contains` now honour table-storage `With` / `Without` filters
  (matched `iter`); shadow-caster instance ordering (two-region layout); glTF
  `AlphaMode::Mask` cutout (alpha-cutoff discard).
- **Physics — perf.** Quadratic costs removed (broadphase pair dedup
  O(P²)→O(P); per-island TGS scratch sized to the island; per-contact constants
  hoisted out of the sweep loop): worst frame 262→46 ms on a 2000-box scene.
- **App — GPU robustness.** Surface `Outdated` / `Lost` now reconfigures the
  swapchain and backs off (rate-limited) instead of freezing or busy-spinning;
  `CloseRequested` shuts down gracefully (runs `Drop` → clean wgpu teardown)
  instead of `process::exit(0)`.

## [0.8.0] — 2026-07-12

A large feature release gathering ~205 commits since `0.2.0`. The whole
workspace continues to ship at one uniform `0.x` version (the staged `1.0`
model in [`docs/ENGINE.md`](docs/ENGINE.md) remains the planned later path). No
crate-level API is promised stable yet; treat any change as potentially
breaking and pin an exact `=0.8.0` if you need reproducibility.

### Added

- **Physics — joints.** First-class `Distance`/`Rope` joint; a generic 6-DoF
  (`D6`) joint with per-axis motors + springs; cone-twist, slider suspension,
  and hinge torsional-spring joints; per-joint compliance, asymmetric cone
  limits, distance reachability, spring-break, and servo motors.
- **Physics — bodies & vehicles.** Consolidated vehicle simulation in
  `gizmo-physics-dynamics` (dynamics is now canonical; the dead rigid vehicle
  path was removed); ECS systems for vehicle/character + ragdoll runtime;
  opt-in aerodynamic drag (½ρCdAv²) for rigid bodies; CCD exposed via bundle
  builders with analytic test ladders; `RigidBodyBundle` derives rotational
  inertia from its collider.
- **Physics — soft bodies & water.** Hardened cloth ↔ rigid-body collision
  (capsule, per-segment edge, averaged push) plus cloth tearing; a Subnautica-
  style water system (`water_at` query, swimming controller, Gerstner waves,
  underwater camera fog) and character oxygen.
- **Physics — ergonomics.** Fluent builders for materials, colliders, bodies
  and bundles; `PhysicsPlugin` auto-steps at the app's fixed timestep;
  `GameplayPhysicsPlugin` registers vehicle/character systems.
- **Rendering.** Textured PBR (normal / metallic-roughness / emissive / AO
  maps); distance-based texture streaming wired end-to-end; AAA smoke VFX
  (soft particles, flipbook, curl-noise, lit) with volumetric ray-marched
  smoke; headless/offscreen renderer (no window/surface); HighPerformance GPU
  adapter preference.
- **Web / WASM.** The deterministic simulation core compiles to `wasm32`, and
  the full engine runs in the browser (WebGPU/WASM) with an audio backend and
  a hardened web surface.
- **Animation & glTF.** Two-bone IK + FABRIK, cubic-Hermite scale tracks;
  `KHR_texture_transform`, `KHR_materials_emissive_strength`, and glTF sampler
  settings honoured.
- **Camera.** Orthographic projection mode (Numpad5 toggle) and
  `screen_to_ray` screen→world picking.
- **CI.** Run-once benchmark gate (and the engine bug it caught).

## [0.2.0] — 2026-06-25

The first release since `0.1.7`. It gathers the entire 1.0-readiness effort
(audit + hardening rounds) and the graphics-stack upgrade, shipped as a single
breaking `0.x` bump. **Upgrading from `0.1.x`? See the
[migration guide](docs/ENGINE.md).**

### Changed (breaking)

- **ECS query API split along the safe/unsafe boundary (closes a soundness hole).**
  `World::query::<Q>(&self)` previously accepted a *mutable* query (`Q = Mut<T>`)
  from a shared `&World`, so two live `Mut<T>` queries (or `Mut<T>` + `&T`) could
  alias the same storage — reachable from **safe code**, with no panic. The query
  surface is now:
  - `World::query::<Q: ReadOnlyQuery>(&self)` — **read-only** (`&T`, `With`/
    `Without`/`Changed`/`Added`, `Or`, and tuples of those).
  - `World::query_mut::<Q>(&mut self)` / `World::borrow_mut::<T>(&mut self)` —
    safe **mutable** access (requires `&mut World`).
  - `unsafe World::query_unchecked::<Q>(&self)` / `borrow_mut_unchecked::<T>` —
    escape hatch for code that only holds `&World` (e.g. inside the parallel
    scheduler's `System::run(&World)`), with a documented `# Safety` contract.

  Migrate by replacing `world.query::<Mut<T>>()` with `world.query_mut::<Mut<T>>()`
  (`borrow_mut` now needs `&mut World`); pure-read call sites are unchanged. On a
  `Query`, `iter`/`get`/`iter_chunks`/`par_for_each`/`entities`/`contains` are
  read-only; use `iter_mut`/`get_mut`/`iter_chunks_mut`/`par_for_each_mut` for
  mutation. Behavior is unchanged (determinism hash identical).
- **`RigidBody` lost its `friction` and `restitution` fields**, and
  `RigidBody::new` is now `new(mass, use_gravity)` (was
  `new(mass, restitution, friction, use_gravity)`). These fields were **dead**:
  the contact solver always sourced friction/restitution from the colliders'
  `PhysicsMaterial` (combined per contact), so setting them on the body did
  nothing — the editor inspector even exposed two no-op sliders. Configure
  contact friction/restitution on the collider material instead. Determinism is
  unchanged (proof the fields never affected the simulation). The scripting layer
  followed suit: the Lua `physics.add_rigidbody(id, mass, use_gravity)` binding
  and `ScriptCommand::AddRigidBody` dropped their (ignored) `restitution`/
  `friction` parameters.
- **Graphics stack upgraded** across the Stage B crates: `wgpu 0.20 → 29`,
  `winit 0.29 → 0.30`, `egui 0.28 → 0.34` (plus `egui-wgpu`/`egui-winit` `0.34`,
  `egui_dock 0.13 → 0.19`, `transform-gizmo-egui 0.3 → 0.9`). Public `wgpu`/
  `winit`/`egui` types in the renderer/window/editor/app/facade move to the new
  versions. See [`docs/ENGINE.md`](docs/ENGINE.md) (§6).
- **`bevy_reflect` is now gated behind an off-by-default `reflect` feature** on
  `gizmo-core`, `gizmo-physics-core`, `gizmo-physics-rigid`, and `gizmo-scene`.
  With default features, scene save/load + snapshots fall back to plain `serde`
  (every reflected component also derives `Serialize`/`Deserialize`), and
  `bevy_reflect` no longer appears in the default public API or — after the
  `gizmo-math` dependency-hygiene fix below — in the Stage A dependency tree.
- **`CollisionEvent.contact_points`** is now an opaque `ContactPoints` newtype
  (`gizmo_physics_core::collision::ContactPoints`) instead of leaking
  `arrayvec::ArrayVec`.
- **96+ public enums/structs marked `#[non_exhaustive]`** (error/shape/event
  enums and `Default`/constructor-guaranteed config structs) so future variants
  and fields are not breaking. Closed leaf math/config types are intentionally
  exempt.
- **Many constructors/loaders now return `Result`/`Option`** instead of
  panicking (`spawn_gltf`, `ComponentRegistry::register`, `SceneData::save/load*`,
  `AudioManager::new/play*`, `NetworkClient/Server::new`, `AppWindow::new`,
  `App::run`, renderer `load_*`, …), and 13 concrete error enums were added.
- **Infallible plain-value getters dropped the `get_` prefix** (`get_neighbors →
  neighbors`, `get_entity_component_types → entity_component_types`,
  `get_log_version → log_version`, `get_engine_torque → engine_torque`,
  `get_entity_names → entity_names`). Fallible `get_*` accessors that return
  `Option`/`Result` keep the prefix, following the usual Rust convention.
- **MSRV raised to `1.92`** (floor set by `egui 0.34`), up from `1.89`. Enforced
  by a CI `msrv` job. Earlier in the cycle the MSRV was empirically set to `1.89`
  (1.82/1.85 fail on transitive `crypto-common`/`wide`/`safe_arch`).
- **`glam` is now re-exported directly** (`pub use glam::{…}` in `gizmo-math`)
  and documented as an official public dependency, rather than via `bevy_math`.

### Added

- **The engine now runs in the browser (WebGPU/WASM).** `gizmo-renderer`,
  `gizmo-app` and the facade build for `wasm32-unknown-unknown` with a web
  feature subset, using a reduced 4-bind-group forward pipeline (browser
  `maxBindGroups = 4`; shadows/deferred/compute disabled on wasm). The new
  `demo-web/` crate (wasm-bindgen + `index.html`) shows a live physics scene in
  the browser and was verified end-to-end in headless Chrome. `gizmo-app`'s wasm
  `resumed` implements the async WebGPU init via `spawn_local`; `gizmo-scripting`
  (mlua) is target-gated to native, and the CI `wasm` job now also builds the
  graphics stack. Audio/networking/scripting remain native-only (RELEASING §4g).
- Deterministic same-platform **rollback netcode** (`gizmo-net`, `rollback`
  feature): `PhysicsWorld::snapshot`/`restore_snapshot` (full internal state incl.
  contact warm-start), a `Transport` trait with real-UDP and loopback impls, and
  a GGPO-style `RollbackSession` that converges under lag + packet loss.
- `PhysicsWorld::state_hash()` sync-hash API (process-stable) for desync
  detection and replay, plus a cross-process determinism oracle.
- **TGS Soft constraint solver** (Box2D-v3-style) for stable tall/high-energy
  stacks, with dormant-pair narrow-phase skipping for wide settled scenes.
- Continuous collision detection (CCD) hardening (no tunnelling), full joint
  library behavioural coverage, island-aware sleeping, and a phase-timed
  `PhysicsMetrics` profiler.
- Property-based and differential test suites across ECS, collision, raycast,
  SAT, ABA/multibody, joints, soft-body, and fracture; a CI matrix
  (ubuntu/macos/windows), a ratcheted `clippy -D warnings` gate, and a headless
  determinism gate.
- `docs/ENGINE.md` (§4 staged-1.0 strategy) and this changelog.

### Fixed

- **`gizmo-math` dependency hygiene:** removed an unused regular `bevy_math`
  dependency that transitively pulled `bevy_reflect` into the Stage A *production*
  dependency tree even with the `reflect` feature off. `bevy_reflect` is now
  absent from the default Stage A tree.
- Numerous correctness fixes across the EPA/GJK contact pipeline, integrator
  (body-space inertia), split-impulse leakage, joint effective-mass, renderer
  mesh winding + skin-weight normalisation + skinned-normal inverse-transpose,
  and post-process depth linearisation (see git history for the per-round audit
  detail).
- **egui 0.34 / winit 0.30 deprecations migrated** off the crate-level
  `#![allow(deprecated)]` bridges left by the graphics upgrade: all mechanical
  egui renames, plus the top-level panel `show(ctx)` pattern migrated to egui
  0.34's root-`Ui` composition (`show_inside`). The only remaining (scoped,
  documented) deprecation is winit's closure `EventLoop::run`/`create_window`
  bridge in `gizmo-app`, whose `ApplicationHandler` migration is deferred.

## [0.1.7] — earlier

Initial published series (`0.1.x`) on crates.io: the ECS, math, physics
(rigid/soft/dynamics), renderer, editor/studio, audio, AI, scripting, and
client-server netcode that make up the engine. See the git history for details.

[0.2.0]: https://github.com/bdrtr/Gizmo/compare/v0.1.7...v0.2.0
[0.1.7]: https://github.com/bdrtr/Gizmo/releases/tag/v0.1.7
