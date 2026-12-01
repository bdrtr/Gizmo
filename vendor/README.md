# vendor/

Third-party crates the engine builds patched, through `[patch.crates-io]` in the root `Cargo.toml`. Not
workspace members (the root's `exclude`), so the engine's lints and tests do not run on them. A published
Gizmo crate does not carry a patch: its users get the crates.io version.

## wgpu-hal 30.0.2 — one framebuffer cache per device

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

**Updating wgpu:** apply `wgpu-hal.patch` to the new wgpu-hal the same way, replace `wgpu-hal/` with the
result and set its version in the root `Cargo.toml`'s `[patch.crates-io]` comment; Aevum's `Cargo.toml`
points here too. If upstream has fixed it (a device-wide cache, or framebuffers kept across encoder
resets), drop the patch and this folder.
