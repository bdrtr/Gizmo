use super::decode_rgba_image_file;
use super::error::AssetError;
use crate::block_compress::Texels;
use std::sync::Arc;

// ============================================================================
//  AssetManager — texture methods
// ============================================================================

/// Whether a texture's name is a mip chain's kept in a file (`kept_chain`).
fn is_kept_chain(name: &str) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    return crate::kept_chain::named(name).is_some();
    #[cfg(target_arch = "wasm32")]
    {
        let _ = name;
        false
    }
}

impl super::AssetManager {
    // ── Internal helpers ──────────────────────────────────────────────────

    /// Resolve a `path_or_uuid` argument to the string key used in
    /// `texture_cache`.  Returns `(resolved_fs_path, cache_key)`.
    ///
    /// The cache key is the UUID string when one is registered, otherwise
    /// the normalised filesystem path.  Keeping cache keys stable across
    /// renames is why UUIDs are preferred.
    fn resolve_texture_cache_key(
        &self,
        path_or_uuid: &str,
    ) -> Result<(String, String), AssetError> {
        let resolved = self.resolve_path_from_meta_source(path_or_uuid)?;
        let cache_key = self
            .get_uuid(&resolved)
            .map(|id| id.to_string())
            .unwrap_or_else(|| resolved.clone());
        Ok((resolved, cache_key))
    }

    /// Upload a single RGBA8 pixel buffer to the GPU, cache the bind group,
    /// and return it.
    ///
    /// Called by async loaders after decoding completes on a worker thread,
    /// and by the procedural texture helpers below.
    ///
    /// # Errors
    ///
    /// Returns an error when:
    /// * `width` or `height` is zero (wgpu would panic on a zero-sized texture).
    /// * `rgba.len()` does not equal `width * height * 4`.
    pub fn install_decoded_material_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        cache_key: &str,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<Arc<wgpu::BindGroup>, AssetError> {
        // Guard against zero-sized textures — wgpu panics on Extent3d { width:0, .. }.
        if width == 0 || height == 0 {
            return Err(AssetError::ZeroDimensionTexture {
                cache_key: cache_key.to_string(),
                width,
                height,
            });
        }

        let expected = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);

        if rgba.len() != expected {
            return Err(AssetError::RgbaSizeMismatch {
                cache_key: cache_key.to_string(),
                got: rgba.len(),
                expected,
                width,
                height,
            });
        }

        let (view, mip_level_count) = self.upload_compressed(
            device,
            queue,
            cache_key,
            rgba,
            width,
            height,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            Texels::Colours,
        );
        let sampler = crate::texture_quality::material_sampler(
            device,
            "linear_repeat_sampler",
            wgpu::AddressMode::Repeat,
            wgpu::AddressMode::Repeat,
            wgpu::FilterMode::Linear,
            wgpu::FilterMode::Linear,
            mip_level_count > 1,
        );
        let bg = self
            .assemble_single_texture_bind_group(device, queue, layout, &view, &sampler, cache_key);
        self.texture_cache.insert(cache_key.to_string(), bg.clone());
        self.base_colour_views
            .insert(cache_key.to_string(), Arc::new(view));
        Ok(bg)
    }

    /// Writes a texture the game fills while it runs — three.js's `DataTexture`: a fog-of-war grid a water
    /// shader reads, a heat map, anything computed. `key` is its name, which a material names as it would a file
    /// ([`MaterialDesc::texture_source`](crate::components::MaterialDesc::texture_source), a map). The pixels are
    /// **data**: RGBA8 read as they are (no sRGB decoding), one level (no mipmaps, which a rewrite would leave
    /// stale), sampled linearly and clamped at the edges.
    ///
    /// The first write makes the texture; a write of the same size rewrites it in place, so every material over
    /// it shows the new pixels with nothing rebuilt. A write of another size makes it again, and returns `true`
    /// then — what the caller rebuilds the materials naming `key` on ([`crate::material_sync::apply_texture_writes`]
    /// does). A material that names it before its first write is drawn white until then.
    ///
    /// # Errors
    /// A zero side, or pixels that are not `width × height × 4` bytes.
    #[allow(clippy::too_many_arguments)]
    pub fn write_data_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        key: &str,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<bool, AssetError> {
        self.write_live_texture(device, queue, layout, key, rgba, (width, height), false)
    }

    /// Writes a **picture** the game draws while it runs — an instrument's screen, a television, a page of
    /// text on a wall: [`write_data_texture`](Self::write_data_texture) with the pixels read as sRGB colours
    /// and every level of the mip chain made again at each write, so it neither shimmers from across the room
    /// nor smears at a grazing angle.
    ///
    /// # Errors
    /// As [`write_data_texture`](Self::write_data_texture).
    #[allow(clippy::too_many_arguments)]
    pub fn write_picture_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        key: &str,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<bool, AssetError> {
        self.write_live_texture(device, queue, layout, key, rgba, (width, height), true)
    }

    /// Both of the above: `picture` is sRGB with mipmaps, data is linear with one level.
    #[allow(clippy::too_many_arguments)]
    fn write_live_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        key: &str,
        rgba: &[u8],
        (width, height): (u32, u32),
        picture: bool,
    ) -> Result<bool, AssetError> {
        if width == 0 || height == 0 {
            return Err(AssetError::ZeroDimensionTexture {
                cache_key: key.to_string(),
                width,
                height,
            });
        }
        let expected = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        if rgba.len() != expected {
            return Err(AssetError::RgbaSizeMismatch {
                cache_key: key.to_string(),
                got: rgba.len(),
                expected,
                width,
                height,
            });
        }
        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let rows = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4 * width),
            rows_per_image: Some(height),
        };
        let (format, levels, usage) = if picture {
            (
                wgpu::TextureFormat::Rgba8UnormSrgb,
                crate::texture_quality::mip_level_count(width, height),
                crate::texture_quality::MIPPED_TEXTURE_USAGE,
            )
        } else {
            (
                wgpu::TextureFormat::Rgba8Unorm,
                1,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            )
        };
        let mips = picture.then(|| {
            &*self
                .picture_mips
                .get_or_insert_with(|| crate::texture_quality::MipmapBlitter::new(device, format))
        });
        let write = |texture: &wgpu::Texture| {
            queue.write_texture(texture.as_image_copy(), rgba, rows, extent);
            if let Some(mips) = mips {
                mips.generate(device, queue, texture, levels);
            }
        };
        if let Some((texture, w, h)) = self.data_textures.get(key) {
            if (*w, *h) == (width, height) && texture.format() == format {
                write(texture);
                return Ok(false);
            }
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(key),
            size: extent,
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        });
        write(&texture);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = crate::texture_quality::material_sampler(
            device,
            "data_texture_sampler",
            wgpu::AddressMode::ClampToEdge,
            wgpu::AddressMode::ClampToEdge,
            wgpu::FilterMode::Linear,
            wgpu::FilterMode::Linear,
            levels > 1,
        );
        let bg =
            self.assemble_single_texture_bind_group(device, queue, layout, &view, &sampler, key);
        let view = Arc::new(view);
        self.texture_cache.insert(key.to_string(), bg);
        self.base_colour_views.insert(key.to_string(), view.clone());
        self.view_cache
            .insert((key.to_string(), true), view.clone());
        self.view_cache.insert((key.to_string(), false), view);
        // (a material over the old texture with other maps is made again)
        let named = format!("{key:?}");
        self.material_cache.retain(|k, _| !k.contains(&named));
        self.data_textures
            .insert(key.to_string(), (texture, width, height));
        Ok(true)
    }

    /// [`upload_rgba_texture`](Self::upload_rgba_texture), then held in blocks where the device reads them
    /// ([`crate::block_compress`]).
    #[allow(clippy::too_many_arguments)]
    fn upload_compressed(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
        rgba: &[u8],
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        texels: Texels,
    ) -> (wgpu::TextureView, u32) {
        let (view, mips) =
            Self::upload_rgba_texture(device, queue, label, rgba, width, height, format);
        self.ensure_material_defaults(device, queue);
        let defaults = self.material_defaults();
        let Some(compressor) = defaults.as_ref().and_then(|d| d.packer.compressor.as_ref()) else {
            return (view, mips);
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("block_compress"),
        });
        match compressor.compress(device, &mut encoder, view.texture(), texels, label) {
            Some(held) => {
                queue.submit(Some(encoder.finish()));
                // (Gives back what the uploads before this one held.)
                let _ = device.poll(wgpu::PollType::Poll);
                (
                    held.create_view(&wgpu::TextureViewDescriptor::default()),
                    mips,
                )
            }
            None => (view, mips),
        }
    }

    /// Uploads checked RGBA8 pixels as a mipmapped texture of `format` and returns its view and its
    /// mip count. `format` is sRGB for a colour, linear for data (a normal or a packed map).
    fn upload_rgba_texture(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
        rgba: &[u8],
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> (wgpu::TextureView, u32) {
        let (texture, mip_level_count) = Self::upload_rgba_mipped(
            device,
            queue,
            label,
            rgba,
            width,
            height,
            format,
            crate::texture_quality::MIPPED_TEXTURE_USAGE,
        );
        (
            texture.create_view(&wgpu::TextureViewDescriptor::default()),
            mip_level_count,
        )
    }

    /// [`Self::upload_rgba_texture`] for a test: `rgba` uploaded and mipmapped as a material texture is.
    #[cfg(test)]
    pub(crate) fn upload_rgba_texture_for_tests(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rgba: &[u8],
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> (wgpu::TextureView, u32) {
        Self::upload_rgba_texture(device, queue, "test", rgba, width, height, format)
    }

    /// [`Self::upload_rgba_texture`]'s texture itself, with its mip count: what the texture pool
    /// copies into a layer of its array (it asks for `COPY_SRC` in `usage` too), so that a pooled
    /// picture is the same pixels at every level.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn upload_rgba_mipped(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
        rgba: &[u8],
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        usage: wgpu::TextureUsages,
    ) -> (wgpu::Texture, u32) {
        let texture_size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };

        let mip_level_count = crate::texture_quality::mip_level_count(width, height);

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            size: texture_size,
            mip_level_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            label: Some(label),
            view_formats: &[],
        });

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * width),
                rows_per_image: Some(height),
            },
            texture_size,
        );

        if mip_level_count > 1 {
            crate::texture_quality::MipmapBlitter::new(device, format).generate(
                device,
                queue,
                &texture,
                mip_level_count,
            );
        }

        (texture, mip_level_count)
    }

    /// Lets go of the textures whose path `gone` names, each read from a file of its own, and of the materials
    /// nothing draws: what [`release_gltf`](Self::release_gltf) does for a model's. What is still drawn holds
    /// its textures itself, so the GPU's memory comes back once it is gone.
    pub fn forget_textures(&mut self, gone: impl Fn(&str) -> bool) {
        self.view_cache.retain(|(path, _), _| !gone(path));
        self.forget_undrawn_materials();
    }

    /// Lets go of the kept mip chains (`….bc7@<levels left out>`, as a material names them) that `held` does
    /// not say are still wanted.
    pub fn forget_chains(&mut self, held: impl Fn(&str) -> bool) {
        #[cfg(not(target_arch = "wasm32"))]
        self.forget_textures(|path| crate::kept_chain::named(path).is_some() && !held(path));
        #[cfg(target_arch = "wasm32")]
        let _ = held;
    }

    /// Materials the cache alone holds are drawn by nothing.
    fn forget_undrawn_materials(&mut self) {
        self.material_cache
            .retain(|_, held| Arc::strong_count(held) > 1);
        let (textures, materials) = (&self.texture_cache, &self.material_cache);
        self.base_colour_views
            .retain(|key, _| textures.contains_key(key) || materials.contains_key(key));
    }

    /// A texture's view, read from `path_or_uuid` as [`load_material_texture`](Self::load_material_texture)
    /// reads one, as sRGB (`srgb`, a colour) or linear (data), uploaded once per path and format.
    ///
    /// `<name>_<width>x<height>_<s>.bc7@<n>` is a mip chain kept in a file as the GPU takes it — BC7 blocks,
    /// level after level, `s` 1 for sRGB — read from its `n`th level down; `.ham` is the same of plain RGBA8.
    /// Its name says whether it is sRGB, not `srgb`. Not in a browser.
    ///
    /// # Errors
    ///
    /// As [`load_material_texture`](Self::load_material_texture): no such file or asset, an image that
    /// does not decode, or one of zero size.
    pub fn load_texture_view(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        path_or_uuid: &str,
        srgb: bool,
    ) -> Result<Arc<wgpu::TextureView>, AssetError> {
        self.load_view(device, queue, layout, path_or_uuid, srgb, Texels::Colours)
    }

    /// [`load_texture_view`](Self::load_texture_view) of a texture whose texels are `texels`.
    fn load_view(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        path_or_uuid: &str,
        srgb: bool,
        texels: Texels,
    ) -> Result<Arc<wgpu::TextureView>, AssetError> {
        // An image inside a glTF file (`gltf_image_key`): there when the file has been imported in
        // this run, and imported now when it has not — a scene that reopens names the textures of a
        // model before or after the mesh loader has read the file, and either order finds them.
        if let Some((file, _)) = super::loaders::split_gltf_image_key(path_or_uuid) {
            let key = (path_or_uuid.to_string(), srgb);
            if let Some(view) = self.view_cache.get(&key) {
                return Ok(view.clone());
            }
            let white = self.create_white_texture(device, queue, layout);
            self.load_gltf_scene(device, queue, layout, white, file)?;
            return self.view_cache.get(&key).cloned().ok_or_else(|| {
                AssetError::GltfImageMissing {
                    key: path_or_uuid.to_string(),
                }
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((file, skip)) = crate::kept_chain::named(path_or_uuid) {
            let key = (path_or_uuid.to_string(), srgb);
            if let Some(view) = self.view_cache.get(&key) {
                return Ok(view.clone());
            }
            let view = crate::kept_chain::load(device, queue, file, skip).map_err(|source| {
                AssetError::KeptChain {
                    path: file.to_string(),
                    source,
                }
            })?;
            let view = Arc::new(view);
            self.view_cache.insert(key, view.clone());
            return Ok(view);
        }
        if self.data_textures.contains_key(path_or_uuid) {
            if let Some(view) = self.view_cache.get(&(path_or_uuid.to_string(), srgb)) {
                return Ok(view.clone());
            }
        }
        let (resolved_path, mut cache_key) = self.resolve_texture_cache_key(path_or_uuid)?;
        if texels == Texels::Normals {
            // (Held as no other slot reads it: a texture of its own if one names the file too.)
            cache_key.insert_str(0, "normal map ");
        }
        if let Some(view) = self.view_cache.get(&(cache_key.clone(), srgb)) {
            return Ok(view.clone());
        }
        let (rgba, width, height) = self.decode_texture_rgba(&resolved_path)?;
        if width == 0 || height == 0 {
            return Err(AssetError::ZeroDimensionTexture {
                cache_key,
                width,
                height,
            });
        }
        let format = if srgb {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        let (view, _) = self.upload_compressed(
            device, queue, &cache_key, &rgba, width, height, format, texels,
        );
        let view = Arc::new(view);
        self.view_cache.insert((cache_key, srgb), view.clone());
        Ok(view)
    }

    /// The bind group a material with base colour `base` and `maps` draws with, built once per set of
    /// sources and shared after.
    ///
    /// With no maps it is [`load_material_texture`](Self::load_material_texture)'s (or the white one's,
    /// for no base colour), so a material that names only a base colour shares the bind group it always
    /// had. A texture that does not load is warned about and drawn as the neutral one in its slot: one
    /// missing file costs that map, not the material.
    pub fn load_material(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        base: Option<&str>,
        maps: &crate::components::MaterialMaps,
    ) -> Arc<wgpu::BindGroup> {
        // The shared default buffer is `MaterialParams::default()`: strengths that ask for nothing
        // else need no buffer of their own.
        let params_neutral = bytemuck::bytes_of(&maps.params())
            == bytemuck::bytes_of(&crate::gpu_types::MaterialParams::default());
        // A glTF image, or a kept mip chain, has no single-texture bind group of its own: it goes through
        // the builder.
        let of_its_own = base.is_none_or(|b| {
            let kept = is_kept_chain(b);
            !kept && super::loaders::split_gltf_image_key(b).is_none()
        });
        if maps.is_empty() && params_neutral && maps.default_sampling() && of_its_own {
            return match base {
                Some(path) => self.load_material_texture(device, queue, layout, path).unwrap_or_else(|error| {
                    tracing::warn!(path, %error, "[Material] base colour texture would not load; drawing white");
                    self.create_white_texture(device, queue, layout)
                }),
                None => self.create_white_texture(device, queue, layout),
            };
        }

        let key = format!("{base:?}|{maps:?}");
        if let Some(cached) = self.material_cache.get(&key) {
            return cached.clone();
        }
        let mut view = |path: &Option<String>,
                        srgb: bool,
                        texels: Texels,
                        slot: &str|
         -> Option<Arc<wgpu::TextureView>> {
            let path = path.as_deref()?;
            self.load_view(device, queue, layout, path, srgb, texels)
                .map_err(|error| tracing::warn!(path, slot, %error, "[Material] map would not load; drawing the neutral one"))
                .ok()
        };
        let base_view = view(
            &base.map(str::to_string),
            true,
            Texels::Colours,
            "base colour",
        );
        let normal = view(&maps.normal, false, Texels::Normals, "normal");
        let metallic_roughness = view(
            &maps.metallic_roughness,
            false,
            Texels::Colours,
            "metallic-roughness",
        );
        let emissive = view(&maps.emissive, true, Texels::Colours, "emissive");
        let occlusion = view(&maps.occlusion, false, Texels::Colours, "occlusion");
        let height = view(&maps.height, false, Texels::Colours, "height");
        // Baked light is a quantity of light, not a colour on a surface: read linear. One named `….srgb.png` is
        // kept sRGB-encoded, which spends its 8 bits where a dim room needs them, and decoded as it is read.
        let encoded = |path: &String| path.ends_with(".srgb.png");
        let encoded = maps.lightmap.as_ref().is_some_and(encoded);
        let lightmap = view(&maps.lightmap, encoded, Texels::Exact, "lightmap");
        // The surface's own textures, one array (`material_pack`). A texture that does not load is
        // white in its layer, so the others keep their places.
        let surface_layers: Vec<Option<Arc<wgpu::TextureView>>> = maps
            .surface
            .iter()
            .map(|p| view(&Some(p.clone()), true, Texels::Colours, "surface"))
            .collect();
        let params = {
            use wgpu::util::DeviceExt;
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("material_params"),
                contents: bytemuck::cast_slice(&[maps.params()]),
                usage: wgpu::BufferUsages::UNIFORM,
            })
        };
        // The sampler only when the material asks for another: the builder's default is tiled and
        // blended with mipmaps, the one every texture is read through unless told otherwise.
        let sampler = (!maps.default_sampling()).then(|| {
            crate::texture_quality::material_sampler(
                device,
                "material_maps_sampler",
                maps.wrap_u.address_mode(),
                maps.wrap_v.address_mode(),
                maps.mag_filter.filter_mode(),
                maps.min_filter.filter_mode(),
                true,
            )
        });
        let mut builder = super::AssetManager::material()
            .params(&params)
            .label("material_maps");
        if let Some(s) = sampler.as_ref() {
            builder = builder.sampler(s);
        }
        if let Some(v) = base_view.as_deref() {
            builder = builder.base_colour(v);
        }
        if let Some(v) = normal.as_deref() {
            builder = builder.normal(v);
        }
        if let Some(v) = metallic_roughness.as_deref() {
            builder = builder.metallic_roughness(v);
        }
        if let Some(v) = emissive.as_deref() {
            builder = builder.emissive(v);
        }
        // A kept chain with no occlusion or height map beside it is the packed texture already (its red is
        // white, whoever kept it sees to that): packed, each material would have an uncompressed copy of it.
        let packed = maps.occlusion.is_none() && maps.height.is_none();
        let packed = packed
            && maps
                .metallic_roughness
                .as_deref()
                .is_some_and(is_kept_chain);
        if let Some(v) = occlusion
            .as_deref()
            .or(metallic_roughness.as_deref().filter(|_| packed))
        {
            builder = builder.occlusion(v);
        }
        if let Some(v) = height.as_deref() {
            builder = builder.height(v);
        }
        if let Some(v) = lightmap.as_deref() {
            builder = builder.lightmap(v);
        }
        let surface = (!surface_layers.is_empty()).then(|| {
            self.ensure_material_defaults(device, queue);
            let d = self
                .material_defaults
                .as_ref()
                .expect("material defaults ensured above");
            let layers: Vec<&wgpu::TextureView> = surface_layers
                .iter()
                .map(|l| l.as_deref().unwrap_or(&d.white_view))
                .collect();
            d.packer.layers(device, queue, &layers)
        });
        if let Some(v) = surface.as_ref() {
            builder = builder.surface(v);
        }
        let bind_group = builder.build(self, device, queue, layout);
        // **Entries no material holds any more go before a new one comes in.** The key holds the
        // strengths (`params`), so every value an animated `emissive_factor` or UV offset takes is a
        // key of its own: kept for good, that was a uniform buffer and a bind group per frame the
        // value moved, for as long as the renderer lived. A material — the game's, the render
        // world's copy of it — holds its bind group's `Arc`; one held by the cache alone is drawn by
        // nothing, and a material that comes back to those sources builds it again (the textures
        // themselves stay, in `view_cache`). Swept on a miss only: the cache grows on nothing else.
        self.forget_undrawn_materials();
        if let Some(view) = base_view {
            self.base_colour_views.insert(key.clone(), view);
        }
        self.material_cache.insert(key, bind_group.clone());
        bind_group
    }

    /// How many material bind groups [`load_material`](Self::load_material) is keeping.
    #[cfg(test)]
    pub(crate) fn material_cache_len(&self) -> usize {
        self.material_cache.len()
    }

    // ── Public load API ───────────────────────────────────────────────────

    /// Load a texture from `path_or_uuid`, uploading it to the GPU on first
    /// access and returning the cached bind group on subsequent calls.
    ///
    /// Supports both filesystem paths and UUID strings registered by the asset
    /// scanner.  Embedded assets (registered with [`AssetManager::embed_asset`](Self::embed_asset))
    /// take priority over filesystem reads.
    pub fn load_material_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        path_or_uuid: &str,
    ) -> Result<Arc<wgpu::BindGroup>, AssetError> {
        // A texture the engine generates is made again, not looked for on disk: its name is what a
        // material built over one is saved with (`texture_source_of`).
        match path_or_uuid {
            Self::CHECKERBOARD_TEXTURE => {
                return Ok(self.create_checkerboard_texture(device, queue, layout))
            }
            Self::UV_DEBUG_TEXTURE => {
                return Ok(self.create_uv_debug_texture(device, queue, layout))
            }
            Self::WHITE_TEXTURE => return Ok(self.create_white_texture(device, queue, layout)),
            _ => {}
        }
        // (a texture the game writes is not a file: its name is its key)
        if self.data_textures.contains_key(path_or_uuid) {
            if let Some(cached) = self.texture_cache.get(path_or_uuid) {
                return Ok(cached.clone());
            }
        }
        let (resolved_path, cache_key) = self.resolve_texture_cache_key(path_or_uuid)?;

        if let Some(cached) = self.texture_cache.get(&cache_key) {
            return Ok(cached.clone());
        }

        let (rgba, w, h) = self.decode_texture_rgba(&resolved_path)?;
        self.install_decoded_material_texture(device, queue, layout, &cache_key, &rgba, w, h)
    }

    /// Evict `path_or_uuid` from the texture cache and reload it from disk.
    ///
    /// Useful for hot-reload workflows where an asset file changes at runtime.
    pub fn reload_material_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        path_or_uuid: &str,
    ) -> Result<Arc<wgpu::BindGroup>, AssetError> {
        // Resolve the key first so we evict the correct entry, then reload.
        let (_, cache_key) = self.resolve_texture_cache_key(path_or_uuid)?;
        self.texture_cache.remove(&cache_key);
        self.load_material_texture(device, queue, layout, path_or_uuid)
    }

    // ── Procedural textures ───────────────────────────────────────────────

    /// The name [`create_white_texture`](Self::create_white_texture)'s bind group is cached under.
    pub const WHITE_TEXTURE: &'static str = "__white_fallback_texture__";
    /// The name [`create_checkerboard_texture`](Self::create_checkerboard_texture)'s is cached under,
    /// and what a material over it is saved as.
    pub const CHECKERBOARD_TEXTURE: &'static str = "__checkerboard_texture__";
    /// The same for [`create_uv_debug_texture`](Self::create_uv_debug_texture).
    pub const UV_DEBUG_TEXTURE: &'static str = "__uv_debug_texture__";

    /// Whether `key` names a texture the engine generates rather than a file.
    #[must_use]
    pub fn is_generated_texture_key(key: &str) -> bool {
        matches!(
            key,
            Self::WHITE_TEXTURE | Self::CHECKERBOARD_TEXTURE | Self::UV_DEBUG_TEXTURE
        )
    }

    /// The name a material bind group from this manager's texture cache was made under — a file's
    /// path or its asset UUID, or a generated texture's name — or `None` for one it did not make, and
    /// for the white one, which is a material with no texture. What lets a material built over a
    /// loaded texture without naming it (`Material::new(renderer.load_texture(path)?)`) be saved as
    /// textured: it was saved white.
    #[must_use]
    pub fn texture_source_of(&self, bind_group: &Arc<wgpu::BindGroup>) -> Option<String> {
        self.texture_cache
            .iter()
            .find(|(_, cached)| Arc::ptr_eq(cached, bind_group))
            .map(|(key, _)| key.clone())
            .filter(|key| key != Self::WHITE_TEXTURE)
    }

    /// The base colour texture a material bind group from this manager was made with — what a
    /// [`Decal`](crate::components::Decal) drawn with it projects on the forward-only path, which has
    /// no G-buffer to draw the bind group over and copies the texture into its decal array instead.
    /// `None` for the white one, which is a material with no texture, and for a bind group this
    /// manager did not make.
    #[must_use]
    pub fn base_colour_view_of(
        &self,
        bind_group: &Arc<wgpu::BindGroup>,
    ) -> Option<Arc<wgpu::TextureView>> {
        fn made<'a>(
            cache: &'a std::collections::HashMap<String, Arc<wgpu::BindGroup>>,
            bind_group: &Arc<wgpu::BindGroup>,
        ) -> Option<&'a String> {
            cache
                .iter()
                .find(|(_, cached)| Arc::ptr_eq(cached, bind_group))
                .map(|(key, _)| key)
        }
        let key = made(&self.texture_cache, bind_group)
            .or_else(|| made(&self.material_cache, bind_group))?;
        self.base_colour_views.get(key).cloned()
    }

    /// Whether `bind_group` is one this manager made: the white material or one in its caches. A
    /// decal over a bind group it did not make has no texture the forward-only path can find.
    #[must_use]
    pub fn made(&self, bind_group: &Arc<wgpu::BindGroup>) -> bool {
        self.texture_cache
            .values()
            .chain(self.material_cache.values())
            .any(|cached| Arc::ptr_eq(cached, bind_group))
    }

    /// Return (creating once) a 1×1 opaque-white texture.
    ///
    /// Used as the default albedo map for materials that specify no texture.
    pub fn create_white_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
    ) -> Arc<wgpu::BindGroup> {
        const KEY: &str = super::AssetManager::WHITE_TEXTURE;

        if let Some(cached) = self.texture_cache.get(KEY) {
            return cached.clone();
        }

        // A fully-neutral material: white base + flat normal + white ORM/emissive
        // + default params. Everything sourced from the shared defaults.
        self.ensure_material_defaults(device, queue);
        let d = self
            .material_defaults()
            .expect("material defaults ensured above");
        let bg = Self::assemble_material_bind_group(
            device,
            layout,
            &d.white_view,
            &d.sampler,
            &d.flat_normal_view,
            &d.white_view,
            &d.white_view,
            &d.pool_placeholder_view,
            &d.white_view,
            &d.params_buffer,
            &d.pool_placeholder_view,
            KEY,
        );
        self.texture_cache.insert(KEY.to_string(), bg.clone());
        bg
    }

    /// Return (creating once) a 256×256 grey checkerboard texture.
    ///
    /// Used for geometry whose material has no texture assigned — makes UVs
    /// immediately visible in the editor.
    pub fn create_checkerboard_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
    ) -> Arc<wgpu::BindGroup> {
        const KEY: &str = super::AssetManager::CHECKERBOARD_TEXTURE;
        const SIZE: u32 = 256;
        const CELL: u32 = 32; // pixels per checker square

        if let Some(cached) = self.texture_cache.get(KEY) {
            return cached.clone();
        }

        let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
        for y in 0..SIZE {
            for x in 0..SIZE {
                let light = ((x / CELL) + (y / CELL)).is_multiple_of(2);
                let luma = if light { 200u8 } else { 50u8 };
                let base = ((y * SIZE + x) * 4) as usize;
                pixels[base] = luma;
                pixels[base + 1] = luma;
                pixels[base + 2] = luma;
                pixels[base + 3] = 255;
            }
        }

        // SIZE and pixel count are compile-time constants; this cannot fail.

        self.install_decoded_material_texture(device, queue, layout, KEY, &pixels, SIZE, SIZE)
            .expect("checkerboard texture creation must not fail")
    }

    /// A generated checkerboard with coloured axes, for seeing a mesh's UV layout — stretched,
    /// mirrored or wrapped texture coordinates are obvious on it and invisible on an ordinary map.
    pub fn create_uv_debug_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
    ) -> Arc<wgpu::BindGroup> {
        const KEY: &str = super::AssetManager::UV_DEBUG_TEXTURE;
        const TEXTURE_SIZE: usize = 8;

        if let Some(cached) = self.texture_cache.get(KEY) {
            return cached.clone();
        }

        let mut palette: [u8; 32] = [
            255, 102, 159, 255, 255, 159, 102, 255, 236, 255, 102, 255, 121, 255, 102, 255, 102,
            255, 198, 255, 102, 198, 255, 255, 121, 102, 255, 255, 236, 102, 255, 255,
        ];

        let mut texture_data = [0u8; TEXTURE_SIZE * TEXTURE_SIZE * 4];
        for y in 0..TEXTURE_SIZE {
            let offset = TEXTURE_SIZE * y * 4;
            texture_data[offset..(offset + TEXTURE_SIZE * 4)].copy_from_slice(&palette);
            palette.rotate_right(4);
        }

        self.install_decoded_material_texture(
            device,
            queue,
            layout,
            KEY,
            &texture_data,
            TEXTURE_SIZE as u32,
            TEXTURE_SIZE as u32,
        )
        .expect("uv debug texture creation must not fail")
    }

    // ── Private GPU helpers ───────────────────────────────────────────────

    /// Decode a texture file to RGBA8, preferring embedded data over disk.
    fn decode_texture_rgba(&self, resolved_path: &str) -> Result<(Vec<u8>, u32, u32), AssetError> {
        if let Some(data) = self.embedded_assets.get(resolved_path) {
            let img = image::load_from_memory(data)
                .map_err(|source| AssetError::ImageDecode {
                    path: std::path::PathBuf::from(resolved_path),
                    source,
                })?
                .to_rgba8();
            let (w, h) = img.dimensions();
            return Ok((img.into_raw(), w, h));
        }

        decode_rgba_image_file(resolved_path)
    }
}

/// The material bind-group cache keeps what is drawn, not every value a material ever took.
#[cfg(test)]
mod material_cache_tests {
    use crate::asset::AssetManager;
    use crate::components::MaterialMaps;
    use std::sync::Arc;

    fn gpu() -> (wgpu::Device, wgpu::Queue, wgpu::BindGroupLayout) {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::NOOP,
            backend_options: wgpu::BackendOptions {
                noop: wgpu::NoopBackendOptions {
                    enable: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("the noop adapter");
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("a noop device");
        let layout = crate::pipeline::layouts::build_layouts(&device).texture;
        (device, queue, layout)
    }

    /// A UV offset of `x`: strengths that are not neutral, so the material gets a bind group of its own.
    fn scrolled(x: f32) -> MaterialMaps {
        MaterialMaps::default().with_uv_transform([1.0, 1.0], 0.0, [x, 0.0])
    }

    /// **A UV offset scrolled for 600 frames keeps one bind group, not 600.** Each frame's value is a
    /// key of its own; until 2026-11-16 every one stayed in the cache with its uniform buffer for
    /// the renderer's lifetime, which is why `MaterialMaps` could not be keyed. The bind groups a
    /// material still holds stay, and the same sources asked for again get the same one.
    #[test]
    fn an_animated_strength_does_not_pile_up_bind_groups() {
        let (device, queue, layout) = gpu();
        let mut assets = AssetManager::new();
        let held: Vec<_> = (0..3)
            .map(|i| {
                assets.load_material(&device, &queue, &layout, None, &scrolled(10.0 + i as f32))
            })
            .collect();
        let mut drawn = assets.load_material(&device, &queue, &layout, None, &scrolled(0.0));
        for frame in 1..600 {
            // What `rebind_changed_materials` does: the material's bind group replaced by the new value's.
            drawn = assets.load_material(
                &device,
                &queue,
                &layout,
                None,
                &scrolled(frame as f32 / 600.0),
            );
        }
        // The three held, the one being drawn, and the one before it — which the material still held
        // while its replacement was made, as `rebind_changed_materials` holds it.
        assert_eq!(
            assets.material_cache_len(),
            5,
            "the cache kept values nothing draws any more"
        );
        for (i, bind_group) in held.iter().enumerate() {
            let again =
                assets.load_material(&device, &queue, &layout, None, &scrolled(10.0 + i as f32));
            assert!(
                Arc::ptr_eq(bind_group, &again),
                "a held material's bind group was dropped and built again"
            );
        }
        drop(drawn);
    }

    /// Kept chains and pictures of their own are let go of by name, and with them the materials nothing draws;
    /// one still drawn keeps its bind group. A lightmap named `….srgb.png` is read as sRGB, another as it is.
    #[test]
    fn textures_are_let_go_of_by_name() {
        let (device, queue, layout) = gpu();
        let dir = std::env::temp_dir().join(format!("gizmo_forget_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let name = |file: &str| dir.join(file).to_string_lossy().into_owned();
        let (wall, floor) = (name("wall_4x4_1.ham"), name("floor_4x4_1.ham"));
        for file in [&wall, &floor] {
            std::fs::write(file, [200u8; (16 + 4 + 1) * 4]).unwrap();
        }
        let (encoded, plain) = (name("a.srgb.png"), name("plain.png"));
        for file in [&encoded, &plain] {
            image::save_buffer(file, &[90; 4], 1, 1, image::ColorType::Rgba8).unwrap();
        }
        let mut assets = AssetManager::new();
        let load = |assets: &mut AssetManager, base: &str, light: &str| {
            let maps = MaterialMaps {
                lightmap: Some(light.to_string()),
                ..Default::default()
            };
            assets.load_material(&device, &queue, &layout, Some(base), &maps)
        };
        let drawn = load(&mut assets, &format!("{wall}@0"), &encoded);
        drop(load(&mut assets, &format!("{floor}@1"), &plain));
        let held = |assets: &AssetManager, part: &str| -> Vec<bool> {
            let names = assets.view_cache.keys();
            let of = names.filter(|(path, _)| path.contains(part));
            of.map(|(_, srgb)| *srgb).collect()
        };
        assert_eq!(held(&assets, "a.srgb.png"), [true]);
        assert_eq!(held(&assets, "plain.png"), [false]);
        assert_eq!(assets.material_cache_len(), 2);
        assets.forget_chains(|path| path.contains("wall"));
        assert_eq!(held(&assets, "wall").len(), 1);
        assert!(held(&assets, "floor").is_empty());
        assert_eq!(held(&assets, "plain.png").len(), 1, "no chain");
        assert_eq!(assets.material_cache_len(), 1);
        assets.forget_textures(|path| path.contains("png"));
        assert!(held(&assets, "png").is_empty());
        let again = load(&mut assets, &format!("{wall}@0"), &encoded);
        assert!(Arc::ptr_eq(&drawn, &again), "what is drawn stays");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
