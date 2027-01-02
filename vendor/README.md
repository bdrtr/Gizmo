# vendor/

Third-party crates the engine builds patched, through `[patch.crates-io]` in the root `Cargo.toml`. Not
workspace members (the root's `exclude`), so the engine's lints and tests do not run on them. A published
Gizmo crate does not carry a patch: its users get the crates.io version.

## wgpu-hal 30.0.2 — one framebuffer cache per device, and staging memory that is the system's

`wgpu-hal.patch` is the whole change against the crates.io source (`patch -p1` from this folder, on a copy
of `~/.cargo/registry/src/*/wgpu-hal-30.0.2` named `wgpu-hal`).

Upstream's Vulkan backend kept framebuffers in each command encoder and destroyed them when the encoder was
reset, and the pool hands encoders out in any order, so every render pass of every frame created a
framebuffer and destroyed one. On a phone's driver each is a kernel memory allocation and a free: on an
Adreno 618 `vkCreateFramebuffer` + `vkDestroyFramebuffer` were 30 % of Aevum's draw thread. The patch keeps
one cache in the device, and destroys a framebuffer with the first of its image views, which wgpu destroys
only once no submission uses it.

Measured on the phone (Aevum, 192 map, two runs each, 2026-12-01): draw thread 23.6 → 19.5 ms,
`encoder.finish` 7.3 → 3.85 ms, frame 36.8 → 35.7 ms.

Since 2026-12-13 it also says that Metal and DirectX 12 can run an early depth test before a fragment
shader that writes its depth (`SHADER_EARLY_DEPTH_TEST`), which the naga below writes for them.

Since 2027-01-02 the Vulkan backend keeps a buffer that the CPU writes and the GPU only copies from
(`MAP_WRITE | COPY_SRC`: every `Queue::write_buffer` and `write_texture`, every upload) in the system's
memory. Upstream asks its allocator for `CpuToGpu`, which prefers memory of the GPU's own that the CPU can
map, where there is any: the CPU then writes across the PCIe bus, and the GPU copies from itself to itself.
On an RTX 4060 under Windows eleven megabytes a frame took 8.8 ms of every core together, and take 1.0. A GPU
with no memory but the system's is served as before.

**Updating wgpu:** apply `wgpu-hal.patch` to the new wgpu-hal the same way, replace `wgpu-hal/` with the
result and set its version in the root `Cargo.toml`'s `[patch.crates-io]` comment; Aevum's `Cargo.toml`
points here too. If upstream has fixed it (a device-wide cache, or framebuffers kept across encoder
resets) and its staging memory is the system's, drop the patch and this folder.

## naga 30.0.2 — an early depth test for Metal and DirectX 12

`naga.patch` is the whole change against the crates.io source (`patch -p1` from this folder, on a copy of
`~/.cargo/registry/src/*/naga-30.0.2` named `naga`, its `.cargo-ok`, `.cargo_vcs_info.json`,
`Cargo.toml.orig` and `Cargo.lock` left out).

A fragment shader that writes its depth, but never nearer than the fragment's, may be told so
(`@early_depth_test(greater_equal)`, naga's `EarlyDepthTest::Allow`), and the GPU may then test the depth
before running it and drop a fragment behind what is drawn, as it does one that writes no depth. Upstream
naga wrote that for Vulkan and OpenGL alone; for Metal it wrote `[[depth(any)]]` and for DirectX
`SV_Depth`, and wgpu-hal said neither could, so there each impostor hidden behind others was shaded and
then thrown away. The patch writes `[[depth(greater)]]` / `[[depth(less)]]` on the depth Metal is given
and `SV_DepthGreaterEqual` / `SV_DepthLessEqual` for DirectX (`EarlyDepthTest::Force`:
`[[early_fragment_tests]]`, `[earlydepthstencil]`), and lets both validate such a module
(`supported_capabilities`). DirectX writes a semantic on a struct that entry points return: there it is
the conditional one only where every entry point that returns the struct has the same test.
`gizmo-renderer`'s `metal_and_directx_are_told_the_impostors_depth_is_never_nearer` checks what is written.

**Updating wgpu:** apply `naga.patch` to the naga of the new wgpu the same way. If upstream writes the
test for Metal and DirectX itself, drop the patch, this folder and the two lines of `wgpu-hal.patch`.
