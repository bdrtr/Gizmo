use std::sync::Arc;

/// Which shading route a [`Material`] takes — which pipeline it is drawn with, and what the
/// fragment shader does with it.
///
/// A type rather than a set of booleans on `Material`, because these are not independent knobs:
/// each one implies a pass, a depth mode and a set of inputs that only make sense together. The
/// two backdrop variants document that reasoning at length.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum MaterialType {
    /// Physically based shading through the deferred G-buffer — the default, and what every
    /// lighting feature (IBL, SSAO, SSGI, clustered lights) applies to.
    Pbr,
    /// Drawn with its albedo exactly as given, with no lighting and no shadow. Interface
    /// elements, debug geometry, anything that should not react to the scene.
    Unlit,
    /// Lighting already baked into the vertex colour, plus the sun's shadow — a static level, a
    /// lightmapped world, anything authored lit. Skips the G-buffer and the point lights: one
    /// forward draw per batch instead of eleven, and it still casts into and receives from the
    /// directional cascades.
    BakedLit,
    /// A generated atmospheric sky: the mesh's geometry is ignored, and the gradient is derived
    /// from the sun's direction and colour. Right when there is no sky asset — see
    /// [`Backdrop`](Self::Backdrop) for when there is.
    Skybox,
    /// A painted backdrop — the scene's OWN sky/panorama geometry, drawn from its own texture
    /// and vertex colour behind everything else.
    ///
    /// Three properties travel together and cannot be set apart: drawn before the world,
    /// locked to the camera (translation removed, rotation kept), and never writing depth. See
    /// [`crate::backdrop`] for where each is enforced and why this is a material type rather
    /// than a set of knobs on [`Material`].
    ///
    /// The difference from [`Skybox`](Self::Skybox) is what reaches the screen: `Skybox`
    /// ignores the mesh entirely and generates an atmospheric gradient from the sun colour,
    /// which is right for "there is no sky asset" and wrong for "here is the sky asset".
    Backdrop,
    /// A painted backdrop that stays **where it was authored**.
    ///
    /// Everything [`Backdrop`](Self::Backdrop) is — drawn before the world, never writing depth,
    /// its own texture and vertex colour — minus the camera lock. It exists because the lock is
    /// right for exactly one authoring convention and wrong for the other, and the two are not
    /// distinguishable from inside the renderer:
    ///
    /// - A backdrop authored as a **shell around the origin** (a sky dome, a cube) is meant to
    ///   follow the viewer. That is [`Backdrop`](Self::Backdrop).
    /// - A backdrop authored as **distant geometry placed in the level** — a panorama ring at the
    ///   edge of the map, silhouette panels on the horizon, a matte painting hung behind a set —
    ///   is meant to stay put and to be approached, parallaxed and passed. Locking it to the
    ///   camera drags a kilometre-wide panel onto the lens. That is this.
    ///
    /// The depth treatment is the same and is what makes both safe: pinned to the far plane, so
    /// whatever is in front wins, however near the panel physically is.
    BackdropPlaced,
    /// An animated water surface: waves, reflection and refraction, and a low fixed roughness.
    Water,
    /// The editor's ground grid — lines that fade with distance and never write depth.
    Grid,
    /// A material the game registered: its own pipeline and shader, which does all of the shading,
    /// drawn forward. For a lit surface of the game's own, see [`CustomSurface`](Self::CustomSurface).
    ///
    /// The id comes from [`MaterialRegistry::register`](crate::custom_material::MaterialRegistry::register).
    ///
    /// This is a variant rather than a wrapper enum around `MaterialType` because it costs nothing:
    /// `Material::material_type` keeps its type, all 56 existing uses keep compiling, and
    /// [`routing`](crate::routing) stays exhaustive — which is the property that module exists for.
    Custom(crate::custom_material::MaterialId),
    /// A surface the game describes in WGSL and the engine lights, as it lights [`Pbr`](Self::Pbr):
    /// through the G-buffer on the deferred path, by the lit forward shader where a draw is forward.
    ///
    /// The id comes from
    /// [`MaterialRegistry::register_surface`](crate::custom_material::MaterialRegistry::register_surface);
    /// see [`SurfaceMaterial`](crate::custom_material::SurfaceMaterial). An id with nothing behind it
    /// draws nothing, as a [`Custom`](Self::Custom) one does.
    CustomSurface(crate::custom_material::SurfaceId),
}

/// How a blended draw combines with what is already on screen behind it.
///
/// Every mode but [`Alpha`](Self::Alpha) makes the material transparent (sorted back to front, no
/// depth write, skipped by the G-buffer, the z-prepass and the shadow pass) — a mode is a way of
/// blending, and an opaque draw does not blend. Honoured by the PBR and unlit routes; baked-lit,
/// water, sky and backdrop materials keep their own blending.
#[derive(
    Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize,
)]
#[non_exhaustive]
pub enum BlendMode {
    /// `src · a + dst · (1 − a)` — glass, a fading object, anything partly see-through. The
    /// default, and the only blending before this type existed.
    #[default]
    Alpha,
    /// `dst + src · a` — light added on top: fire, sparks, glows, a laser. Order-independent, and
    /// it can only brighten.
    Additive,
    /// `dst · src` — the surface behind filtered through this colour: tinted glass, a dark
    /// stain, a coloured shadow. Alpha is **not** consulted (fixed-function blending cannot
    /// weigh a product by it without a premultiplied output); fade toward white instead, which
    /// multiplies by one. It can only darken.
    Multiply,
    /// `src + dst · (1 − a)` — the colour is taken as already multiplied by alpha: a texture
    /// authored premultiplied, or a glow that should add where its alpha is zero.
    Premultiplied,
}

impl BlendMode {
    /// The fixed-function blend state this mode is.
    pub fn state(self) -> wgpu::BlendState {
        use wgpu::{BlendComponent, BlendFactor as F, BlendOperation as Op};
        // Destination alpha is left as it was by every mode but `Alpha`: the HDR target's alpha
        // is not read as coverage anywhere, and keeping it means a glow cannot punch a hole in it.
        let keep_alpha = BlendComponent {
            src_factor: F::Zero,
            dst_factor: F::One,
            operation: Op::Add,
        };
        match self {
            Self::Alpha => wgpu::BlendState::ALPHA_BLENDING,
            Self::Additive => wgpu::BlendState {
                color: BlendComponent {
                    src_factor: F::SrcAlpha,
                    dst_factor: F::One,
                    operation: Op::Add,
                },
                alpha: keep_alpha,
            },
            Self::Multiply => wgpu::BlendState {
                color: BlendComponent {
                    src_factor: F::Dst,
                    dst_factor: F::Zero,
                    operation: Op::Add,
                },
                alpha: keep_alpha,
            },
            Self::Premultiplied => wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
        }
    }

    /// The three modes that need pipelines of their own, in the order
    /// [`SceneState::blend_variant`](crate::pipeline::SceneState::blend_variant) stores them.
    pub const VARIANTS: [BlendMode; 3] = [Self::Additive, Self::Multiply, Self::Premultiplied];
}

/// How a surface is shaded: its textures (behind the bind group), its PBR scalars, and which
/// route through the renderer it takes.
///
/// Build one with [`Material::new`] and the `with_*` chain rather than by struct literal — the
/// builders clamp their inputs and set the matching [`MaterialType`], and several of them also
/// flip [`Self::is_transparent`] from the albedo's alpha.
///
/// One `Material` is typically shared by many entities: the bind group is behind an `Arc`, and the
/// per-entity values that can still differ ride [`InstanceRaw`](crate::gpu_types::InstanceRaw)
/// instead.
#[derive(Clone)]
pub struct Material {
    /// The texture bind group — albedo, normal, metallic-roughness, occlusion, emissive and the
    /// per-material parameter buffer.
    pub bind_group: Arc<wgpu::BindGroup>,
    /// The layer of a [`TexturePool`](crate::texture_pool::TexturePool) array the base colour is,
    /// for a material made with [`Material::from_pool`]; `None` for one whose base colour is its own
    /// texture (binding 0). Held: the layer stays this picture's while a clone of the material lives.
    /// Runtime state, like the bind group, and not described ([`MaterialDesc`]).
    pub pool: Option<crate::texture_pool::PoolSlot>,
    /// Base colour tint (linear), multiplied into the albedo texture. `w` is alpha.
    pub albedo: gizmo_math::Vec4,
    /// Perceptual roughness, 0 = mirror, 1 = fully diffuse.
    pub roughness: f32,
    /// Metalness, 0 = dielectric, 1 = metal. Values in between are physically meaningless and
    /// exist only for blend maps.
    pub metallic: f32,
    /// Anisotropic highlight strength — brushed metal, hair, vinyl. 0 = isotropic.
    pub anisotropy: f32,
    /// A second, smoother specular layer over the base — car paint, lacquer. 0 = none.
    pub clear_coat: f32,
    /// How rough that layer is, from [`MIN_COAT_ROUGHNESS`], a hard lacquer, to 1. A rougher coat has a
    /// broader, dimmer highlight and a blurrier reflection: worn paint, a satin varnish.
    pub clear_coat_roughness: f32,
    /// How much light scatters through the surface — skin, wax, leaves, cloth. 0 = opaque.
    ///
    /// What comes through takes its colour from the albedo, deepened. On a thin
    /// [double-sided](Self::is_double_sided) sheet — a sail, a leaf, a lampshade — it is the share
    /// of the sun on the far side that shows on the near one: the sheet glows where the sun is
    /// behind it, and what stands between it and the sun still casts its shadow on that glow. A
    /// glTF's `KHR_materials_diffuse_transmission` factor is read into it.
    pub subsurface: f32,
    /// Light that reaches the surface no matter where the sun is (linear RGB).
    ///
    /// Read by [`MaterialType::BakedLit`], which is otherwise a bare multiply chain — vertex
    /// colour × instance albedo × texture — with nothing that can lift content authored dark.
    /// It is added to the baked term BEFORE the albedo/texture multiply, so a lifted surface
    /// still shows its own colour instead of washing toward grey:
    ///
    /// ```text
    /// rgb = (baked · shadow + ambient) · albedo · texture + emissive
    /// ```
    ///
    /// The units are the same linear HDR the rest of the pipeline works in, ahead of exposure
    /// and the ACES curve — and that curve has a steep toe (`aces(x) ≈ 0.214·x` as `x → 0`),
    /// so lifting a near-black scene takes more here than the arithmetic suggests. Defaults to
    /// zero, which reproduces the previous shading bit-for-bit.
    ///
    /// Not read by the PBR path, which gets its ambient from the environment/IBL instead.
    pub ambient: gizmo_math::Vec3,
    /// Light the surface emits itself (linear RGB), added AFTER the albedo/texture multiply so
    /// a black surface can still glow — the same relationship glTF's `emissiveFactor` has to
    /// base colour.
    ///
    /// Read by every lit path, `Pbr` and [`MaterialType::BakedLit`] alike, and added to what an
    /// emissive map gives ([`maps`](Self::maps)). Defaults to zero. A glTF material's
    /// `emissiveFactor` lands here when it has no emissive texture, and multiplies the texture when
    /// it has one.
    pub emissive: gizmo_math::Vec3,
    /// Where the albedo texture came from; `None` for an untextured material. Used for
    /// reloading and for recognising an already-loaded texture.
    pub texture_source: Option<String>,
    /// The material's other maps — normal, metallic-roughness, emissive, occlusion, lightmap — by
    /// where they come from, with their strengths. Like [`texture_source`](Self::texture_source), data
    /// the bind group is built from: change either and [`crate::material_sync`] builds the bind group
    /// again — and so does a material made in code whose maps were set before its first frame (see
    /// `bound_maps`). A material built by hand with maps the bind group holds but these do not name
    /// ([`AssetManager::material`](crate::asset::AssetManager::material)) keeps its bind group until
    /// one of them changes.
    pub maps: MaterialMaps,
    /// The shading route — see [`MaterialType`].
    pub material_type: MaterialType,
    /// Whether this draw goes into the transparent bucket: sorted back to front, alpha blended,
    /// and not written into the G-buffer.
    pub is_transparent: bool,
    /// Whether back faces are drawn. Needed for anything modelled as a single sheet — foliage,
    /// cloth, a flat pane.
    pub is_double_sided: bool,
    /// Discard texels whose final alpha falls below this. **0 disables it**, which is every
    /// material that does not ask.
    ///
    /// A cut-out — foliage on a quad, a chain-link fence, a pierced railing — is opaque geometry
    /// with holes in it, not a transparent surface. Blending it works only until something
    /// coplanar has to stay put underneath: the sorted pass cannot hold a decal against the
    /// surface it sits on. Discarding keeps the draw in the opaque pass, where depth is written
    /// and order does not matter, so both survive.
    ///
    /// The G-buffer path has had this since the glTF loader learned `AlphaMode::Mask`; this is
    /// the same threshold, reachable from a [`Material`] and honoured by the baked-lit pipeline
    /// as well.
    pub alpha_cutoff: f32,
    /// How this draw blends, if it is transparent — see [`BlendMode`]. Set it with
    /// [`with_blend_mode`](Self::with_blend_mode), which also makes the material transparent.
    pub blend_mode: BlendMode,
    /// How much light a non-metal mirrors head on: F0, in `[`[`MIN_REFLECTANCE`]`, 1]`.
    ///
    /// [`DIELECTRIC_REFLECTANCE`] (0.04, plastic, glass, skin) unless set. Water is about 0.02,
    /// a gem 0.1 and up. It moves the highlight and the environment reflection and takes from the
    /// diffuse what it adds there, on both render paths and in screen-space reflections.
    ///
    /// A metal's F0 is its albedo, so this fades out with [`metallic`](Self::metallic). It is one
    /// number: a tinted highlight on a non-metal has no G-buffer channel to travel in.
    pub reflectance: f32,
    /// How much light goes through the surface instead of scattering off it: glass, a thin
    /// plastic, ice. 0 = none. Set it with [`with_transmission`](Self::with_transmission), which
    /// also routes the material out of the G-buffer.
    ///
    /// The light that passes is tinted by [`albedo`](Self::albedo), blurred by
    /// [`roughness`](Self::roughness) and bent by [`reflectance`](Self::reflectance) over
    /// [`thickness`](Self::thickness); the highlight and the reflection stay. Alpha plays no part
    /// and the surface writes depth. A metal lets nothing through. Only a
    /// [`MaterialType::Pbr`] material and a game's surface ([`MaterialType::CustomSurface`]) read
    /// this; a surface over a volume (water) sets `Surface::absorption` and is dimmed by the depth
    /// behind it.
    ///
    /// It looks at the frame, so only what is on screen shows through, and what is itself
    /// transparent does not: see [`crate::transmission`].
    pub transmission: f32,
    /// How far light travels inside the surface, in metres, which is how far the picture behind
    /// it is displaced. 0 = a thin pane, which bends nothing.
    pub thickness: f32,
    /// The colour white light becomes after [`attenuation_distance`](Self::attenuation_distance) inside
    /// the material: what a bottle's green or a pool's blue is. Through
    /// [`thickness`](Self::thickness) the light behind keeps `color ^ (thickness / distance)` of
    /// itself, a channel at a time. glTF's `KHR_materials_volume`. White by default.
    pub attenuation_color: gizmo_math::Vec3,
    /// See [`attenuation_color`](Self::attenuation_color), in metres. 0 = no attenuation, the default.
    pub attenuation_distance: f32,
    /// The colour of a non-metal's reflection: its F0, [`reflectance`](Self::reflectance)'s number, a
    /// channel at a time. White by default, which is no tint. glTF's `KHR_materials_specular`
    /// `specularColorFactor`. A metal's F0 is its albedo, so this fades out with
    /// [`metallic`](Self::metallic) as `reflectance` does.
    pub specular_tint: gizmo_math::Vec3,
    /// How much of the rain ([`Renderer::wetness`](crate::Renderer::wetness)) soaks in, 0 … 1. A porous
    /// surface — asphalt, concrete, wood, cloth, the default 1 — darkens as water fills its pores and
    /// holds puddles on the flat; a sealed one — paint, glass, metal, plastic, rubber, 0 — sheds it:
    /// it takes the water's film, as smooth as a soaked surface, and neither darkens nor holds a puddle.
    /// A car painted 0 is not darkened like the road it drives on, nor a puddle slid across its roof
    /// with the world (Lagarde, "Water drop 2b", 2013: darkening is the pores').
    pub porosity: f32,
    /// Drawn over everything already in the frame: no depth test, no depth write, blended, after
    /// every other blended draw (three.js's `depthTest: false` with a high `renderOrder`). A ground
    /// marker that has to show through the building it rings, a target outline seen through a wall.
    /// Sorted back to front among themselves. Set it with [`with_on_top`](Self::with_on_top).
    ///
    /// An unlit material's ([`MaterialType::Unlit`]): a lit one draws as it would without it.
    pub on_top: bool,
    /// Blended, but showing its nearest layer alone: what lies behind a see-through object shows through
    /// it, and its own far side does not. A blended mesh is drawn in the order of its triangles, not of
    /// their distance, so a closed or folded one — a ghosted building, a molecule's surface over what it
    /// holds — is otherwise painted over itself at random. Its depth is drawn first, then its colour
    /// where it is nearest. Set it with [`with_single_layer`](Self::with_single_layer).
    ///
    /// The depth stays: what blends and is drawn after it, nearer or by
    /// [`render_order`](crate::components::MeshRenderer::render_order), does not show behind it. Back faces
    /// count only if the material is [double-sided](Self::is_double_sided), unlike any other blended
    /// draw's. Objects drawn as one batch, or one `MeshInstances` set, are one such object.
    ///
    /// A lit material's ([`MaterialType::Pbr`]) that blends by [`BlendMode::Alpha`] and cuts nothing
    /// ([`alpha_cutoff`](Self::alpha_cutoff)); any other draws as it would without it.
    pub single_layer: bool,
    /// Drawn once: into the G-buffer, writing its own depth there, and not laid into the depth prepass
    /// first. The prepass is a second pass over the geometry, so that the G-buffer pass shades each pixel
    /// once however many surfaces overlap it; where the geometry is many times denser than its shading is
    /// dear — a molecule of millions of atoms, a point cloud, a mesh of millions of small triangles — it
    /// costs more than it saves. Measured 2026-12-11 in `gizmol` (an RTX 3050 laptop, 1920 × 1080): a
    /// virus's 2.4 million atoms as balls and sticks, 77.5 ms a frame with the prepass and 45.0 without;
    /// its ribbons, 12.6 and 8.1. Set it with [`with_drawn_once`](Self::with_drawn_once).
    ///
    /// The picture is the same but where two of its surfaces lie at the same depth, which the prepass
    /// gives to the last drawn and this to the first. A lit material's on the deferred path, opaque or cut
    /// out; elsewhere — the forward-only path, which has no prepass, or a blended draw — it changes
    /// nothing, and a baked-lit material is drawn once already.
    pub drawn_once: bool,
    /// The maps [`bind_group`](Self::bind_group) was built from. Set by whatever builds it: a
    /// description, the glTF loader ([`Self::mark_maps_bound`]); [`Material::new`] takes it as none.
    /// When [`maps`](Self::maps) differs from it the first time `material_sync` sees the material,
    /// the bind group is built again from `maps` — a material made in code with a map set before its
    /// first frame was taken as it was, and the map ignored.
    bound_maps: MaterialMaps,
}

/// The smoothest a clear coat gets, and what one that says nothing is. Any smoother and the highlight is
/// a point too small and too bright to read as anything.
pub const MIN_COAT_ROUGHNESS: f32 = 0.08;

/// The F0 of a non-metal that says nothing: index of refraction 1.5.
pub const DIELECTRIC_REFLECTANCE: f32 = 0.04;

/// The lowest [`Material::reflectance`]. A zero in the instance's slot means "not set", and a
/// highlight this faint (a fortieth of the default) is already invisible.
pub const MIN_REFLECTANCE: f32 = 0.001;

/// F0 at normal incidence for an index of refraction, against air.
pub fn reflectance_from_ior(ior: f32) -> f32 {
    let r = (ior - 1.0) / (ior + 1.0);
    r * r
}

/// A material's maps besides its base colour, by where each comes from, and how strongly each
/// applies — what [`Material::maps`] and [`MaterialDesc::maps`] hold, and what a scene saves.
///
/// A path is read as [`Material::texture_source`] is (a file, an embedded asset or an asset's
/// UUID). The normal, metallic-roughness, occlusion and height maps are data and are read linear; the
/// emissive map and the surface's own textures are colours and are read as sRGB, as the base colour
/// is. A map that is `None`, or does not load, is the neutral one: flat, white, white, white.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct MaterialMaps {
    /// A tangent-space normal map.
    pub normal: Option<String>,
    /// How far the normal map tilts the surface: 1 as authored, 0 flat. glTF's `normalTexture.scale`.
    pub normal_scale: f32,
    /// Roughness in green and metalness in blue, multiplying [`Material::roughness`] and
    /// [`Material::metallic`]: glTF's packing.
    pub metallic_roughness: Option<String>,
    /// Light the surface gives off, as a picture: multiplied by
    /// [`emissive_factor`](Self::emissive_factor) and added to [`Material::emissive`].
    pub emissive: Option<String>,
    /// The emissive map's multiplier, linear RGB. White by default, so a map set is a map seen; with
    /// no emissive map it is not used.
    pub emissive_factor: gizmo_math::Vec3,
    /// Ambient occlusion in red: 1 is open. Drawn into the metallic-roughness map's red, glTF's ORM
    /// (`material_pack`); the same path for both is an ORM texture, used as it is.
    pub occlusion: Option<String>,
    /// How much of the occlusion map applies: 0 none, 1 all. glTF's `occlusionTexture.strength`.
    pub occlusion_strength: f32,
    /// **The surface's relief**, as a picture: how high it stands at each texel, in red, white at the
    /// mesh and black [`height_depth`](Self::height_depth) under it — what scanned materials call a
    /// displacement map. The mesh stays as it is; the eye's ray is followed down into the texture
    /// (parallax occlusion), so that from close by the crests stand in front of the hollows and throw the
    /// sun's shadow into them. The mesh's outline stays flat, and so does the shadow it casts. Fades out
    /// where the relief is under a pixel or so.
    pub height: Option<String>,
    /// How deep the height map's black lies under its white, in metres, whatever the texture's tiling
    /// or the instance's scale. 0 is flat.
    pub height_depth: f32,
    /// **Baked light**, as a picture: the light that reaches the surface from everything static —
    /// the sun bouncing off the walls, the lamps that never move — worked out ahead of time, in a
    /// baking tool, and laid over the mesh's **second** UV set (`Vertex::lightmap_uv`, glTF's
    /// `TEXCOORD_1`). Read **linear** (it is a quantity of light, not a colour), and the surface's
    /// albedo is lit by it in place of the ambient and the irradiance volume; the lights that are
    /// on the scene still add their direct light and shadows, and reflections still show — so a
    /// lightmap is what does not change, and the lights are what does.
    pub lightmap: Option<String>,
    /// How strong the lightmap is: 1 as baked. Its exposure, for a lightmap baked darker or
    /// brighter than the scene is drawn.
    pub lightmap_intensity: f32,
    /// The UV every texture of the material is read at, moved: scaled, then turned (radians), then
    /// offset. glTF's `KHR_texture_transform`. The identity by default.
    pub uv_scale: [f32; 2],
    /// See [`uv_scale`](Self::uv_scale).
    pub uv_rotation: f32,
    /// See [`uv_scale`](Self::uv_scale).
    pub uv_offset: [f32; 2],
    /// What a texture read past its edge across U finds. glTF's sampler `wrapS`.
    pub wrap_u: TextureWrap,
    /// Across V. glTF's `wrapT`.
    pub wrap_v: TextureWrap,
    /// How a texture shown larger than it is fills the pixels between its texels: blended, or the
    /// nearest one (pixel art). glTF's `magFilter`.
    pub mag_filter: TextureFilter,
    /// **The surface's own textures**, by path: what a custom surface
    /// ([`MaterialType::CustomSurface`]) or a shader graph samples beyond the maps above — a
    /// terrain's grass, rock and sand. One array at binding 5 of the material's group, a layer each in
    /// this order (`t_surface` in `gizmo::material`), drawn at the size of the largest and read as
    /// sRGB colours. A shader graph's are its own (`ShaderGraph::textures`), written here when it is
    /// resolved.
    pub surface: Vec<String>,
    /// How one shown smaller is read. glTF's `minFilter`.
    pub min_filter: TextureFilter,
}

/// What a texture read past its edge finds — see [`MaterialMaps::wrap_u`].
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
#[non_exhaustive]
pub enum TextureWrap {
    /// The texture again: tiling.
    #[default]
    Repeat,
    /// Its edge texel, stretched.
    Clamp,
    /// The texture again, mirrored every other time.
    Mirror,
}

impl TextureWrap {
    /// As wgpu says it.
    #[must_use]
    pub fn address_mode(self) -> wgpu::AddressMode {
        match self {
            Self::Repeat => wgpu::AddressMode::Repeat,
            Self::Clamp => wgpu::AddressMode::ClampToEdge,
            Self::Mirror => wgpu::AddressMode::MirrorRepeat,
        }
    }

    /// From wgpu's; a border colour, which no material sets, reads as a clamp.
    #[must_use]
    pub fn from_address_mode(mode: wgpu::AddressMode) -> Self {
        match mode {
            wgpu::AddressMode::Repeat => Self::Repeat,
            wgpu::AddressMode::MirrorRepeat => Self::Mirror,
            _ => Self::Clamp,
        }
    }
}

/// How a texture is filtered — see [`MaterialMaps::mag_filter`].
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
#[non_exhaustive]
pub enum TextureFilter {
    /// Blended between texels.
    #[default]
    Linear,
    /// The nearest texel, hard-edged.
    Nearest,
}

impl TextureFilter {
    /// As wgpu says it.
    #[must_use]
    pub fn filter_mode(self) -> wgpu::FilterMode {
        match self {
            Self::Linear => wgpu::FilterMode::Linear,
            Self::Nearest => wgpu::FilterMode::Nearest,
        }
    }

    /// From wgpu's.
    #[must_use]
    pub fn from_filter_mode(mode: wgpu::FilterMode) -> Self {
        match mode {
            wgpu::FilterMode::Nearest => Self::Nearest,
            _ => Self::Linear,
        }
    }
}

impl Default for MaterialMaps {
    /// No maps, every strength as authored.
    fn default() -> Self {
        Self {
            normal: None,
            normal_scale: 1.0,
            metallic_roughness: None,
            emissive: None,
            emissive_factor: gizmo_math::Vec3::ONE,
            occlusion: None,
            occlusion_strength: 1.0,
            height: None,
            height_depth: 0.02,
            lightmap: None,
            lightmap_intensity: 1.0,
            uv_scale: [1.0, 1.0],
            uv_rotation: 0.0,
            uv_offset: [0.0, 0.0],
            wrap_u: TextureWrap::Repeat,
            wrap_v: TextureWrap::Repeat,
            mag_filter: TextureFilter::Linear,
            min_filter: TextureFilter::Linear,
            surface: Vec::new(),
        }
    }
}

impl MaterialMaps {
    /// A UV transform for every texture of the material: scale, then rotation (radians), then offset.
    #[must_use]
    pub fn with_uv_transform(mut self, scale: [f32; 2], rotation: f32, offset: [f32; 2]) -> Self {
        self.uv_scale = scale;
        self.uv_rotation = rotation;
        self.uv_offset = offset;
        self
    }

    /// How every texture of the material is read past its edges and between its texels.
    #[must_use]
    pub fn with_sampling(
        mut self,
        wrap_u: TextureWrap,
        wrap_v: TextureWrap,
        mag: TextureFilter,
        min: TextureFilter,
    ) -> Self {
        self.wrap_u = wrap_u;
        self.wrap_v = wrap_v;
        self.mag_filter = mag;
        self.min_filter = min;
        self
    }

    /// Whether its textures are read as every texture is by default: tiled and blended.
    #[must_use]
    pub fn default_sampling(&self) -> bool {
        (self.wrap_u, self.wrap_v, self.mag_filter, self.min_filter)
            == (
                TextureWrap::Repeat,
                TextureWrap::Repeat,
                TextureFilter::Linear,
                TextureFilter::Linear,
            )
    }

    /// Whether no map is named: the material's bind group needs nothing but its base colour.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.normal.is_none()
            && self.metallic_roughness.is_none()
            && self.emissive.is_none()
            && self.occlusion.is_none()
            && self.height.is_none()
            && self.lightmap.is_none()
            && self.surface.is_empty()
    }

    /// The per-material constants the shader reads beside the maps: the strengths, with the emissive
    /// factor only when there is an emissive map (the default map is white, and would otherwise glow).
    #[must_use]
    pub fn params(&self) -> crate::gpu_types::MaterialParams {
        let emissive = if self.emissive.is_some() {
            self.emissive_factor.to_array()
        } else {
            [0.0; 3]
        };
        crate::gpu_types::MaterialParams::new(
            emissive,
            self.normal_scale,
            self.occlusion_strength,
            crate::gpu_types::UvTransform {
                offset: self.uv_offset,
                rotation: self.uv_rotation,
                scale: self.uv_scale,
            },
            0.0,
        )
        .with_lightmap(if self.lightmap.is_some() {
            self.lightmap_intensity
        } else {
            0.0
        })
        .with_relief(if self.height.is_some() {
            self.height_depth
        } else {
            0.0
        })
    }

    /// A lightmap, at `intensity` (1 as baked) — see [`lightmap`](Self::lightmap).
    #[must_use]
    pub fn with_lightmap(mut self, path: impl Into<String>, intensity: f32) -> Self {
        self.lightmap = Some(path.into());
        self.lightmap_intensity = intensity;
        self
    }

    /// A normal map.
    #[must_use]
    pub fn with_normal(mut self, path: impl Into<String>, scale: f32) -> Self {
        self.normal = Some(path.into());
        self.normal_scale = scale;
        self
    }

    /// A metallic-roughness map.
    #[must_use]
    pub fn with_metallic_roughness(mut self, path: impl Into<String>) -> Self {
        self.metallic_roughness = Some(path.into());
        self
    }

    /// An emissive map and its multiplier.
    #[must_use]
    pub fn with_emissive(mut self, path: impl Into<String>, factor: gizmo_math::Vec3) -> Self {
        self.emissive = Some(path.into());
        self.emissive_factor = factor;
        self
    }

    /// An occlusion map and how much of it applies.
    #[must_use]
    pub fn with_occlusion(mut self, path: impl Into<String>, strength: f32) -> Self {
        self.occlusion = Some(path.into());
        self.occlusion_strength = strength;
        self
    }

    /// A height map, its black `depth` metres under its white — see [`height`](Self::height).
    #[must_use]
    pub fn with_height(mut self, path: impl Into<String>, depth: f32) -> Self {
        self.height = Some(path.into());
        self.height_depth = depth;
        self
    }

    /// With these as the surface's own textures ([`surface`](Self::surface)), in this order.
    #[must_use]
    pub fn with_surface<S: Into<String>>(mut self, paths: impl IntoIterator<Item = S>) -> Self {
        self.surface = paths.into_iter().map(Into::into).collect();
        self
    }
}

/// Everything a [`Material`] is, minus the one thing a file cannot hold: the bind group.
///
/// **This is the material a scene saves.** `Material` owns an `Arc<wgpu::BindGroup>` — a handle to
/// live GPU state — so it cannot be serialized, and for as long as that was the end of the story a
/// scene round trip silently dropped every material a user had authored: the albedo they picked,
/// the roughness they dialled in, the texture they chose. The editor said the save worked.
///
/// Everything else on `Material` is data, including [`Material::texture_source`], the path the
/// albedo came from — which is what makes rebuilding the bind group on load possible rather than
/// hypothetical.
///
/// The pair is kept in step by two systems in [`crate::material_sync`]: one writes a description
/// for every live material, the other builds a material for every description that has none.
///
/// In a file, a field left out is the [`Default`]'s (`#[serde(default)]` on the struct): a scene
/// written by hand says `"MaterialDesc": "(albedo:(1.0,0.2,0.1,1.0))"` and no more. The first
/// thirteen fields used to be required, so that line failed to read and the entity came up without
/// its material (2026-12-20).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MaterialDesc {
    /// See [`Material::albedo`].
    pub albedo: gizmo_math::Vec4,
    /// See [`Material::roughness`].
    pub roughness: f32,
    /// See [`Material::metallic`].
    pub metallic: f32,
    /// See [`Material::anisotropy`].
    pub anisotropy: f32,
    /// See [`Material::clear_coat`].
    pub clear_coat: f32,
    /// See [`Material::clear_coat_roughness`]. A scene that does not say gets the hard lacquer.
    #[serde(default = "default_coat_roughness")]
    pub clear_coat_roughness: f32,
    /// See [`Material::subsurface`].
    pub subsurface: f32,
    /// See [`Material::ambient`].
    pub ambient: gizmo_math::Vec3,
    /// See [`Material::emissive`].
    pub emissive: gizmo_math::Vec3,
    /// See [`Material::texture_source`] — and note this is the field the resolve step reads to
    /// rebuild the bind group. `None` resolves to the renderer's white 1×1, which is what an
    /// untextured material already draws with.
    pub texture_source: Option<String>,
    /// See [`Material::maps`]. `#[serde(default)]`: scenes saved before it read as no maps.
    #[serde(default)]
    pub maps: MaterialMaps,
    /// See [`Material::material_type`].
    pub material_type: MaterialType,
    /// See [`Material::is_transparent`].
    pub is_transparent: bool,
    /// See [`Material::is_double_sided`].
    pub is_double_sided: bool,
    /// See [`Material::alpha_cutoff`].
    pub alpha_cutoff: f32,
    /// See [`Material::blend_mode`]. `#[serde(default)]`: scenes saved before it read as alpha.
    #[serde(default)]
    pub blend_mode: BlendMode,
    /// See [`Material::reflectance`]. A scene that does not say gets the default.
    #[serde(default = "default_reflectance")]
    pub reflectance: f32,
    /// See [`Material::transmission`].
    #[serde(default)]
    pub transmission: f32,
    /// See [`Material::thickness`].
    #[serde(default)]
    pub thickness: f32,
    /// See [`Material::attenuation_color`].
    #[serde(default = "default_attenuation_color")]
    pub attenuation_color: gizmo_math::Vec3,
    /// See [`Material::attenuation_distance`].
    #[serde(default)]
    pub attenuation_distance: f32,
    /// See [`Material::specular_tint`].
    #[serde(default = "default_attenuation_color")]
    pub specular_tint: gizmo_math::Vec3,
    /// See [`Material::porosity`]. A scene saved before it had one is porous, as it was drawn then.
    #[serde(default = "default_porosity")]
    pub porosity: f32,
    /// See [`Material::on_top`]. `#[serde(default)]`: scenes saved before it read as depth-tested.
    #[serde(default)]
    pub on_top: bool,
    /// See [`Material::single_layer`]. `#[serde(default)]`: scenes saved before it blend as they did.
    #[serde(default)]
    pub single_layer: bool,
    /// See [`Material::drawn_once`]. `#[serde(default)]`: scenes saved before it have their prepass.
    #[serde(default)]
    pub drawn_once: bool,
}

fn default_attenuation_color() -> gizmo_math::Vec3 {
    gizmo_math::Vec3::ONE
}

fn default_porosity() -> f32 {
    1.0
}

fn default_coat_roughness() -> f32 {
    MIN_COAT_ROUGHNESS
}

fn default_reflectance() -> f32 {
    DIELECTRIC_REFLECTANCE
}

impl From<&Material> for MaterialDesc {
    /// **Destructured exhaustively on purpose**, with no `..`: a field added to [`Material`] and
    /// forgotten here is a compile error rather than a value that silently stops being saved.
    /// That is the failure this whole pair exists to prevent, so it is worth spending the
    /// compiler on rather than a test — and a test could not do it anyway, since building a
    /// `Material` needs a live GPU bind group.
    fn from(m: &Material) -> Self {
        let Material {
            bind_group: _,
            pool: _,
            bound_maps: _,
            albedo,
            roughness,
            metallic,
            anisotropy,
            clear_coat,
            clear_coat_roughness,
            subsurface,
            ambient,
            emissive,
            texture_source,
            maps,
            material_type,
            is_transparent,
            is_double_sided,
            alpha_cutoff,
            blend_mode,
            reflectance,
            transmission,
            thickness,
            attenuation_color,
            attenuation_distance,
            specular_tint,
            porosity,
            on_top,
            single_layer,
            drawn_once,
        } = m;
        Self {
            albedo: *albedo,
            roughness: *roughness,
            metallic: *metallic,
            anisotropy: *anisotropy,
            clear_coat: *clear_coat,
            clear_coat_roughness: *clear_coat_roughness,
            subsurface: *subsurface,
            ambient: *ambient,
            emissive: *emissive,
            texture_source: texture_source.clone(),
            maps: maps.clone(),
            material_type: *material_type,
            is_transparent: *is_transparent,
            is_double_sided: *is_double_sided,
            alpha_cutoff: *alpha_cutoff,
            blend_mode: *blend_mode,
            reflectance: *reflectance,
            transmission: *transmission,
            thickness: *thickness,
            attenuation_color: *attenuation_color,
            attenuation_distance: *attenuation_distance,
            specular_tint: *specular_tint,
            porosity: *porosity,
            on_top: *on_top,
            single_layer: *single_layer,
            drawn_once: *drawn_once,
        }
    }
}

impl MaterialDesc {
    /// The material this description asks for, over a bind group the caller has built (from
    /// [`Self::texture_source`], or the renderer's white texture when it is `None`).
    pub fn into_material(self, bind_group: std::sync::Arc<wgpu::BindGroup>) -> Material {
        Material {
            bind_group,
            pool: None,
            albedo: self.albedo,
            roughness: self.roughness,
            metallic: self.metallic,
            anisotropy: self.anisotropy,
            clear_coat: self.clear_coat,
            clear_coat_roughness: self.clear_coat_roughness,
            subsurface: self.subsurface,
            ambient: self.ambient,
            emissive: self.emissive,
            texture_source: self.texture_source,
            bound_maps: self.maps.clone(),
            maps: self.maps,
            material_type: self.material_type,
            is_transparent: self.is_transparent,
            is_double_sided: self.is_double_sided,
            alpha_cutoff: self.alpha_cutoff,
            blend_mode: self.blend_mode,
            reflectance: self.reflectance,
            transmission: self.transmission,
            thickness: self.thickness,
            attenuation_color: self.attenuation_color,
            attenuation_distance: self.attenuation_distance,
            specular_tint: self.specular_tint,
            porosity: self.porosity,
            on_top: self.on_top,
            single_layer: self.single_layer,
            drawn_once: self.drawn_once,
        }
    }
}

impl Default for MaterialDesc {
    /// The neutral PBR material — what [`Material::new`] builds over a bind group. White albedo,
    /// mid roughness, no metal, every extra knob at zero.
    fn default() -> Self {
        Self {
            albedo: gizmo_math::Vec4::new(1.0, 1.0, 1.0, 1.0),
            roughness: 0.5,
            metallic: 0.0,
            anisotropy: 0.0,
            clear_coat: 0.0,
            clear_coat_roughness: MIN_COAT_ROUGHNESS,
            subsurface: 0.0,
            // Zero: the neutral element of both terms, so a material built today shades
            // exactly as it did before these fields existed.
            ambient: gizmo_math::Vec3::ZERO,
            emissive: gizmo_math::Vec3::ZERO,
            texture_source: None,
            maps: MaterialMaps::default(),
            material_type: MaterialType::Pbr,
            is_transparent: false,
            is_double_sided: false,
            alpha_cutoff: 0.0,
            blend_mode: BlendMode::Alpha,
            reflectance: DIELECTRIC_REFLECTANCE,
            transmission: 0.0,
            thickness: 0.0,
            attenuation_color: gizmo_math::Vec3::ONE,
            attenuation_distance: 0.0,
            specular_tint: gizmo_math::Vec3::ONE,
            porosity: 1.0,
            on_top: false,
            single_layer: false,
            drawn_once: false,
        }
    }
}

/// The `with_*` builders, written once and expanded on both [`Material`] and [`MaterialDesc`].
///
/// Their bodies touch only the fields the two share, so one text serves both — and a builder
/// added here is on both, which is what keeps "describe a material without a GPU" from drifting
/// into a smaller, older dialect of "build one".
macro_rules! material_builders {
    () => {
        /// Configures this as a PBR material.
        /// Note: if `albedo.w < 1.0` is given, `is_transparent` is set to `true` automatically.
        /// `roughness` and `metallic` are clamped into [0.0, 1.0].
        pub fn with_pbr(mut self, albedo: gizmo_math::Vec4, roughness: f32, metallic: f32) -> Self {
            self.albedo = albedo;
            self.roughness = roughness.clamp(0.0, 1.0);
            self.metallic = metallic.clamp(0.0, 1.0);
            self.material_type = MaterialType::Pbr;
            if albedo.w < 1.0 {
                self.is_transparent = true;
            }
            self
        }

        /// Sets [`Material::maps`]: the normal, metallic-roughness, emissive and occlusion maps the bind
        /// group is built from.
        pub fn with_maps(mut self, maps: MaterialMaps) -> Self {
            self.maps = maps;
            self
        }

        /// Sets [`Material::anisotropy`], clamped into `[0, 1]`.
        pub fn with_anisotropy(mut self, anisotropy: f32) -> Self {
            self.anisotropy = anisotropy.clamp(0.0, 1.0);
            self
        }

        /// Sets [`Material::clear_coat`], clamped into `[0, 1]`.
        pub fn with_clear_coat(mut self, clear_coat: f32) -> Self {
            self.clear_coat = clear_coat.clamp(0.0, 1.0);
            self
        }

        /// Sets [`Material::clear_coat_roughness`], clamped into `[`[`MIN_COAT_ROUGHNESS`]`, 1]`.
        pub fn with_clear_coat_roughness(mut self, roughness: f32) -> Self {
            self.clear_coat_roughness = roughness.clamp(MIN_COAT_ROUGHNESS, 1.0);
            self
        }

        /// Sets [`Material::subsurface`], clamped into `[0, 1]`.
        pub fn with_subsurface(mut self, subsurface: f32) -> Self {
            self.subsurface = subsurface.clamp(0.0, 1.0);
            self
        }

        /// Sets [`Material::reflectance`] directly, clamped into `[`[`MIN_REFLECTANCE`]`, 1]`.
        pub fn with_reflectance(mut self, reflectance: f32) -> Self {
            self.reflectance = reflectance.clamp(MIN_REFLECTANCE, 1.0);
            self
        }

        /// Sets [`Material::reflectance`] from an index of refraction: `((n - 1) / (n + 1))²`, so
        /// 1.5 is the default 0.04, 1.33 water and 2.42 diamond. 1.0 is a surface that mirrors nothing.
        pub fn with_ior(self, ior: f32) -> Self {
            self.with_reflectance(reflectance_from_ior(ior))
        }

        /// Sets [`Material::transmission`], clamped into `[0, 1]`. Above zero the material is drawn
        /// after the opaque world and out of the G-buffer, as a transparent one is.
        pub fn with_transmission(mut self, transmission: f32) -> Self {
            self.transmission = transmission.clamp(0.0, 1.0);
            if self.transmission > 0.0 {
                self.is_transparent = true;
            }
            self
        }

        /// Sets [`Material::thickness`], in metres, floored at zero.
        pub fn with_thickness(mut self, thickness: f32) -> Self {
            self.thickness = thickness.max(0.0);
            self
        }

        /// Sets [`Material::specular_tint`], each channel floored at zero.
        pub fn with_specular_tint(mut self, tint: gizmo_math::Vec3) -> Self {
            self.specular_tint = tint.max(gizmo_math::Vec3::ZERO);
            self
        }

        /// Sets [`Material::porosity`], clamped into `[0, 1]`: 0 for paint, glass, metal and the like, which
        /// shed the rain.
        pub fn with_porosity(mut self, porosity: f32) -> Self {
            self.porosity = porosity.clamp(0.0, 1.0);
            self
        }

        /// Sets [`Material::attenuation_color`] and [`Material::attenuation_distance`]: the colour white
        /// light becomes after `distance` metres inside. Each channel clamped into `[0, 1]`, the distance
        /// floored at zero, where it means none.
        pub fn with_attenuation(mut self, color: gizmo_math::Vec3, distance: f32) -> Self {
            self.attenuation_color = color.clamp(gizmo_math::Vec3::ZERO, gizmo_math::Vec3::ONE);
            self.attenuation_distance = distance.max(0.0);
            self
        }

        /// How much of the light behind comes through [`Material::thickness`] of this material, a channel
        /// at a time: `attenuation_color ^ (thickness / attenuation_distance)`, white with no attenuation or
        /// no thickness.
        #[must_use]
        pub fn volume_transmittance(&self) -> gizmo_math::Vec3 {
            if self.attenuation_distance <= 0.0 || self.thickness <= 0.0 {
                return gizmo_math::Vec3::ONE;
            }
            let k = self.thickness / self.attenuation_distance;
            let c = self.attenuation_color;
            gizmo_math::Vec3::new(c.x.powf(k), c.y.powf(k), c.z.powf(k))
        }

        /// Whether the draw loops send this to the glass pass: the engine's own material or a game's
        /// surface ([`MaterialType::CustomSurface`]), which has a glass pipeline of its own. The surface
        /// had one and was never sent to it until 2026-11-16, so a surface could not let light through.
        #[must_use]
        pub fn is_transmissive(&self) -> bool {
            self.transmission > 0.0
                && self.is_transparent
                && matches!(
                    self.material_type,
                    MaterialType::Pbr | MaterialType::CustomSurface(_)
                )
        }

        /// Sets transparency by hand.
        /// Careful: `with_pbr`, `with_unlit` and `with_water` may change transparency automatically
        /// from the albedo's alpha (w). If you want a definite value, call this last in the builder
        /// chain.
        pub fn with_transparent(mut self, transparent: bool) -> Self {
            self.is_transparent = transparent;
            self
        }

        /// Set the cut-out threshold. See [`Self::alpha_cutoff`]; `0.0` turns it off.
        #[must_use]
        pub fn with_alpha_cutoff(mut self, cutoff: f32) -> Self {
            self.alpha_cutoff = cutoff.clamp(0.0, 1.0);
            self
        }

        /// Blends this material with `mode` (see [`BlendMode`]). Any mode but `Alpha` also makes it
        /// transparent; `Alpha` leaves transparency as it was.
        #[must_use]
        pub fn with_blend_mode(mut self, mode: BlendMode) -> Self {
            self.blend_mode = mode;
            if mode != BlendMode::Alpha {
                self.is_transparent = true;
            }
            self
        }

        /// Draws this over everything already in the frame — see [`Self::on_top`]. Also makes it
        /// transparent: it blends, and writes no depth.
        #[must_use]
        pub fn with_on_top(mut self, on_top: bool) -> Self {
            self.on_top = on_top;
            if on_top {
                self.is_transparent = true;
            }
            self
        }

        /// Shows this blended material's nearest layer alone — see [`Self::single_layer`]. How much of
        /// what is behind shows is the albedo's alpha, which this leaves as it was.
        #[must_use]
        pub fn with_single_layer(mut self, single_layer: bool) -> Self {
            self.single_layer = single_layer;
            self
        }

        /// Draws this into the G-buffer alone, with no depth prepass before — see [`Self::drawn_once`].
        #[must_use]
        pub fn with_drawn_once(mut self, drawn_once: bool) -> Self {
            self.drawn_once = drawn_once;
            self
        }

        /// Sets whether back faces are drawn.
        pub fn with_double_sided(mut self, double_sided: bool) -> Self {
            self.is_double_sided = double_sided;
            self
        }

        /// A material that uses light baked into the vertex colour and still receives the sun's
        /// shadow, and the lights its bake does not hold.
        ///
        /// The light is already in the vertex colour, so PBR is unnecessary — but the shadows of dynamic
        /// objects standing in front of the world cannot be in the file, and neither can a light that moves
        /// through it: a car's headlights. A light that is not [`in_bake`](crate::components::PointLight::in_bake)
        /// (the default) lights the surface as it lights any surface; one that is — a street lamp the bake
        /// holds — adds only its reflection off the surface's rain (`Renderer::wetness`).
        ///
        /// To lift a dark scene use [`with_ambient`](Self::with_ambient) and
        /// [`with_emissive`](Self::with_emissive); both default to zero.
        pub fn with_baked_lit(mut self, albedo: gizmo_math::Vec4) -> Self {
            self.albedo = albedo;
            self.material_type = MaterialType::BakedLit;
            if albedo.w < 1.0 {
                self.is_transparent = true;
            }
            self
        }

        /// Sets [`Material::ambient`] — the light that reaches the surface with the sun out of the
        /// picture. Negative components are clamped to zero (an ambient that subtracts light is
        /// always a bug, and it would make the shader's `lit + ambient` go negative).
        ///
        /// Only [`MaterialType::BakedLit`] reads it; see the field for the exact expression.
        pub fn with_ambient(mut self, ambient: gizmo_math::Vec3) -> Self {
            self.ambient = ambient.max(gizmo_math::Vec3::ZERO);
            self
        }

        /// Sets [`Material::emissive`] — light the surface emits itself, independent of its albedo
        /// and of the sun's shadow. Negative components are clamped to zero.
        ///
        /// Added on top of the lit result by the PBR paths (forward and deferred) and by
        /// [`MaterialType::BakedLit`]; see the field for the exact expression.
        pub fn with_emissive(mut self, emissive: gizmo_math::Vec3) -> Self {
            self.emissive = emissive.max(gizmo_math::Vec3::ZERO);
            self
        }

        /// Configures this as an unlit material (unaffected by lighting).
        /// Note: if `albedo.w < 1.0` is given, `is_transparent` is set to `true` automatically.
        pub fn with_unlit(mut self, albedo: gizmo_math::Vec4) -> Self {
            self.albedo = albedo;
            self.material_type = MaterialType::Unlit;
            if albedo.w < 1.0 {
                self.is_transparent = true;
            }
            self
        }

        /// Configures this as a generated atmospheric sky — see [`MaterialType::Skybox`]. The mesh's
        /// own geometry and texture are ignored; for a painted sky use
        /// [`with_backdrop`](Self::with_backdrop).
        pub fn with_skybox(mut self) -> Self {
            self.material_type = MaterialType::Skybox;
            self
        }

        /// Configures this material as a painted backdrop: the mesh's own texture and vertex
        /// colour, drawn before the world, locked to the camera and writing no depth. See
        /// [`MaterialType::Backdrop`].
        ///
        /// `albedo` is a tint multiplied into every pixel; pass [`Vec4::ONE`](gizmo_math::Vec4::ONE)
        /// to get the artwork unmodified. Unlike the other builders this does NOT flip
        /// `is_transparent` on a sub-1.0 alpha, because it does not need to: the backdrop pipeline
        /// always alpha-blends, and `is_transparent` would additionally move the draw into the
        /// transparent bucket — which is exactly where a backdrop must not be.
        pub fn with_backdrop(mut self, albedo: gizmo_math::Vec4) -> Self {
            self.albedo = albedo;
            self.material_type = MaterialType::Backdrop;
            self
        }

        /// Configures this material as a painted backdrop that stays where it was authored — see
        /// [`MaterialType::BackdropPlaced`].
        ///
        /// Same three-line contract as [`with_backdrop`](Self::with_backdrop) — drawn before the
        /// world, its own pixels, no depth write — except that the geometry keeps its place instead
        /// of following the camera. Reach for it when the backdrop is *in* the level rather than
        /// *around* the viewer.
        pub fn with_backdrop_placed(mut self, albedo: gizmo_math::Vec4) -> Self {
            self.albedo = albedo;
            self.material_type = MaterialType::BackdropPlaced;
            self
        }

        /// Configures this as a water material.
        /// `roughness` is set to 0.05 and `metallic` to 0.0, the defaults for water.
        /// Note: if `base_albedo.w < 1.0` is given, `is_transparent` is set to `true`
        /// automatically.
        pub fn with_water(mut self, base_albedo: gizmo_math::Vec4) -> Self {
            self.albedo = base_albedo;
            self.roughness = 0.05;
            self.metallic = 0.0;
            self.material_type = MaterialType::Water;
            if base_albedo.w < 1.0 {
                self.is_transparent = true;
            }
            self
        }

        /// Records where the albedo texture came from. This does not load anything — the bind group
        /// already holds the texture; this is the path it was loaded from.
        pub fn with_texture_source(mut self, path: String) -> Self {
            self.texture_source = Some(path);
            self
        }
    };
}

impl Material {
    /// A neutral PBR material over the given bind group: white albedo, mid roughness, no metal,
    /// and every extra knob at zero — [`MaterialDesc::default`] over `bind_group`.
    pub fn new(bind_group: Arc<wgpu::BindGroup>) -> Self {
        MaterialDesc::default().into_material(bind_group)
    }

    /// A neutral PBR material whose base colour is a picture in a
    /// [`TexturePool`](crate::texture_pool::TexturePool): [`Material::new`] over the pool array's
    /// bind group, with the picture's layer. Every material from one array has the same bind group,
    /// so objects drawn with them batch together where their meshes share buffers.
    #[must_use]
    pub fn from_pool(texture: &crate::texture_pool::PooledTexture) -> Self {
        let mut material = Self::new(texture.bind_group().clone());
        material.pool = Some(texture.slot().clone());
        material
    }

    /// Says that [`bind_group`](Self::bind_group) was built from [`maps`](Self::maps) as they are
    /// now — for a loader that builds both itself (the glTF importer), so the material is not built
    /// again on its first frame.
    pub fn mark_maps_bound(&mut self) {
        self.bound_maps = self.maps.clone();
    }

    /// The maps [`bind_group`](Self::bind_group) was built from.
    pub(crate) fn bound_maps(&self) -> &MaterialMaps {
        &self.bound_maps
    }

    pub(crate) fn set_bound_maps(&mut self, maps: MaterialMaps) {
        self.bound_maps = maps;
    }

    /// Whether [`maps`](Self::maps) is what [`bind_group`](Self::bind_group) was built from.
    #[must_use]
    pub fn maps_are_bound(&self) -> bool {
        self.maps == self.bound_maps
    }

    material_builders!();
}

impl MaterialDesc {
    /// The neutral PBR material, as a description — no GPU, no bind group.
    ///
    /// **This is how a material is made where there is no device**: an `on_enter` hook, a system,
    /// a level loader. Spawn it beside a [`MeshSource`](gizmo_core::component::MeshSource) and a
    /// [`MeshRenderer`](crate::components::MeshRenderer), and the draw path builds the
    /// [`Material`] (`material_sync::resolve_material_descriptions`) and the mesh (the asset
    /// loader) the next frame. It has every `with_*` builder `Material` has:
    ///
    /// ```
    /// use gizmo_renderer::components::{BlendMode, MaterialDesc};
    /// use gizmo_math::{Vec3, Vec4};
    ///
    /// let crystal = MaterialDesc::new()
    ///     .with_unlit(Vec4::new(0.3, 1.0, 0.8, 0.9))
    ///     .with_emissive(Vec3::new(0.5, 2.0, 1.6))
    ///     .with_blend_mode(BlendMode::Additive);
    /// assert!(crystal.is_transparent);
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    material_builders!();
}

#[cfg(test)]
mod description_builder_tests {
    use super::*;
    use gizmo_math::{Vec3, Vec4};

    /// The builders on a description follow the same rules as on a material — they are the same
    /// text — and a chain of them lands every value it names. Checked on the description because
    /// it needs no GPU; `Material`'s copy is the same macro expansion.
    #[test]
    fn a_description_built_in_a_chain_has_every_value_it_was_given() {
        let d = MaterialDesc::new()
            .with_pbr(Vec4::new(0.2, 0.4, 0.6, 1.0), 1.7, -0.3)
            .with_emissive(Vec3::new(1.0, -2.0, 3.0))
            .with_double_sided(true)
            .with_alpha_cutoff(0.4);
        assert_eq!(d.albedo, Vec4::new(0.2, 0.4, 0.6, 1.0));
        assert_eq!(
            (d.roughness, d.metallic),
            (1.0, 0.0),
            "with_pbr clamps into [0, 1]"
        );
        assert_eq!(
            d.emissive,
            Vec3::new(1.0, 0.0, 3.0),
            "negative emission is clamped"
        );
        assert!(d.is_double_sided && !d.is_transparent);
        assert_eq!(d.alpha_cutoff, 0.4);

        let crystal = MaterialDesc::new()
            .with_unlit(Vec4::ONE)
            .with_blend_mode(BlendMode::Additive);
        assert_eq!(crystal.material_type, MaterialType::Unlit);
        assert!(
            crystal.is_transparent,
            "a non-alpha blend mode makes the material transparent"
        );
        assert!(
            MaterialDesc::new()
                .with_unlit(Vec4::new(1.0, 1.0, 1.0, 0.5))
                .is_transparent
        );
    }

    /// `new` is the neutral material, and a chain with no builders resolves to it.
    #[test]
    fn a_new_description_is_the_neutral_pbr_material() {
        let d = MaterialDesc::new();
        assert_eq!(d, MaterialDesc::default());
        assert_eq!(d.material_type, MaterialType::Pbr);
        assert_eq!((d.albedo, d.roughness, d.metallic), (Vec4::ONE, 0.5, 0.0));
        assert!(
            !d.is_transparent && d.texture_source.is_none() && d.blend_mode == BlendMode::Alpha
        );
    }
}

#[cfg(test)]
mod baked_lit_shading_tests {
    //! What `BakedLit` computes, checked as arithmetic.
    //!
    //! The effect of these knobs is a picture, and this crate can neither open a surface nor
    //! read a pixel — so nothing here claims the scene looks right. What IS checked is the
    //! expression the fragment shader evaluates, mirrored below: that the knobs default to
    //! inert (the bit-identical promise), and that when set they can lift content the bare
    //! multiply chain has no way to lift. `Material` itself owns a `wgpu::BindGroup` and so
    //! cannot be built without a device; these take the field values directly.

    /// Mirror of the tail of `fs_main` in `shaders/baked_lit.wgsl`:
    ///
    /// ```text
    /// lit    = baked · (1 − sun_share + sun_share · vis)
    /// colour = (lit + ambient) · albedo · texture + emissive
    /// ```
    fn baked_lit_rgb(
        vcol: [f32; 3],
        albedo: [f32; 3],
        tex: [f32; 3],
        vis: f32,
        ambient: [f32; 3],
        emissive: [f32; 3],
    ) -> [f32; 3] {
        const SUN_SHARE: f32 = 0.45;
        let shade = 1.0 - SUN_SHARE + SUN_SHARE * vis;
        std::array::from_fn(|c| (vcol[c] * shade + ambient[c]) * (albedo[c] * tex[c]) + emissive[c])
    }

    /// The expression as it stood before the knobs existed: `baked · shade · albedo · texture`.
    fn baked_lit_rgb_before_knobs(
        vcol: [f32; 3],
        albedo: [f32; 3],
        tex: [f32; 3],
        vis: f32,
    ) -> [f32; 3] {
        const SUN_SHARE: f32 = 0.45;
        let shade = 1.0 - SUN_SHARE + SUN_SHARE * vis;
        std::array::from_fn(|c| vcol[c] * shade * (albedo[c] * tex[c]))
    }

    // The property the brief asks to be stated as checked, not hoped: with both knobs at their
    // defaults, every existing scene shades to the same bits it did before.
    #[test]
    fn zero_knobs_reproduce_the_old_expression_exactly() {
        let cases = [
            ([1.0, 1.0, 1.0], [1.0, 1.0, 1.0], [1.0, 1.0, 1.0], 1.0),
            ([0.5, 0.5, 0.5], [1.0, 0.8, 0.6], [0.25, 0.5, 0.75], 0.0),
            (
                [0.502, 0.376, 0.251],
                [0.9, 0.9, 0.9],
                [0.502, 0.502, 0.502],
                0.5,
            ),
            ([0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [1.0, 1.0, 1.0], 1.0),
            ([1.0, 0.0, 0.25], [0.3, 1.0, 0.7], [1.0, 0.1, 0.9], 0.375),
        ];
        for (vcol, albedo, tex, vis) in cases {
            let now = baked_lit_rgb(vcol, albedo, tex, vis, [0.0; 3], [0.0; 3]);
            let before = baked_lit_rgb_before_knobs(vcol, albedo, tex, vis);
            // Bit equality, not an epsilon: adding a literal 0.0 and multiplying by the same
            // factors in the same order must not perturb a single mantissa bit.
            assert_eq!(
                now.map(f32::to_bits),
                before.map(f32::to_bits),
                "default knobs changed the shading for vcol={vcol:?} albedo={albedo:?} \
                 tex={tex:?} vis={vis}"
            );
        }
    }

    // The reported failure mode: a mid-dark surface (vertex colour 128/255 over a 128/255
    // texture) lands at ~0.25 linear before exposure and the ACES toe, and a darker one
    // (64/255 over 64/255) at ~0.06 — from which nothing downstream can recover it, because
    // `BakedLit` had no term that adds.
    #[test]
    fn ambient_lifts_a_scene_the_multiply_chain_cannot() {
        let dark = 64.0 / 255.0;
        let unlifted = baked_lit_rgb([dark; 3], [1.0; 3], [dark; 3], 1.0, [0.0; 3], [0.0; 3]);
        assert!(
            unlifted[0] < 0.07,
            "premise: the bare chain really is this dark ({unlifted:?})"
        );

        let lifted = baked_lit_rgb([dark; 3], [1.0; 3], [dark; 3], 1.0, [0.35; 3], [0.0; 3]);
        assert!(
            lifted[0] > unlifted[0] * 2.0,
            "ambient must be able to more than double a dark surface: {unlifted:?} → {lifted:?}"
        );
        // Ambient is incident light, so it goes through the surface: it must scale with albedo,
        // not flood every material to the same grey.
        let dim_surface = baked_lit_rgb([dark; 3], [0.25; 3], [dark; 3], 1.0, [0.35; 3], [0.0; 3]);
        assert!(
            dim_surface[0] < lifted[0],
            "a dark-albedo surface must stay darker than a white one under the same ambient"
        );
        // …and it must keep the surface's hue rather than washing it toward neutral.
        let red = baked_lit_rgb(
            [dark; 3],
            [1.0, 0.2, 0.2],
            [1.0; 3],
            1.0,
            [0.4; 3],
            [0.0; 3],
        );
        assert!(
            red[0] > red[1] * 2.0,
            "white ambient greyed out a red surface: {red:?}"
        );
    }

    #[test]
    fn emissive_glows_through_a_black_surface_and_through_shadow() {
        // Emissive is the surface emitting, so albedo and texture must not gate it — a lit
        // window in a black wall is the whole use case.
        let black_wall =
            baked_lit_rgb([0.0; 3], [0.0; 3], [0.0; 3], 1.0, [0.0; 3], [1.5, 1.2, 0.6]);
        assert_eq!(black_wall, [1.5, 1.2, 0.6]);
        // Nor may the sun's shadow dim it: a fully shadowed emitter emits the same.
        let shadowed = baked_lit_rgb([0.5; 3], [1.0; 3], [1.0; 3], 0.0, [0.0; 3], [1.5, 1.2, 0.6]);
        let lit = baked_lit_rgb([0.5; 3], [1.0; 3], [1.0; 3], 1.0, [0.0; 3], [1.5, 1.2, 0.6]);
        for c in 0..3 {
            assert!(
                (shadowed[c] - lit[c] - (0.5 * 0.55 - 0.5)).abs() < 1e-5,
                "shadow must move only the baked term, not the emissive one"
            );
        }
    }

    // The shader is text; this mirror is Rust. Nothing else notices if they drift apart.
    #[test]
    fn the_shader_still_computes_the_mirrored_expression() {
        let src = include_str!("../shaders/baked_lit.wgsl");
        assert!(
            // `.xyz` since the instance emissive's `w` carries `receives_shadows` (2026-11-02).
            src.contains("let colour = (lit + in.inst_ambient) * base + in.inst_emissive.xyz;"),
            "baked_lit.wgsl no longer matches `baked_lit_rgb` — update both or neither"
        );
        assert!(
            src.contains("let lit = baked * (1.0 - sun_share + sun_share * vis);"),
            "baked_lit.wgsl's shadow term no longer matches the mirror"
        );
        // ITEM 5: the vertex colour must be taken as authored. A length test that rewrites
        // near-black to white cannot tell "no attribute" from "painted black".
        assert!(
            !src.contains("length(baked)"),
            "the near-black vertex colour is being second-guessed again"
        );
        // ITEM 6: vertex alpha has to survive to the fragment output or nothing downstream
        // can blend with it.
        assert!(
            src.contains("@location(1) color: vec4<f32>"),
            "baked_lit.wgsl dropped the vertex colour's alpha channel"
        );
        assert!(
            src.contains("in.color.a * in.inst_albedo.a * tex.a"),
            "vertex alpha no longer reaches the fragment's output alpha"
        );
    }
}

#[cfg(test)]
mod hand_written_tests {
    use super::MaterialDesc;

    /// A description that names only its colour reads, the rest the default's; and a file that
    /// names everything still reads as written.
    #[test]
    fn a_description_with_only_its_colour_reads() {
        let red: MaterialDesc =
            ron::from_str("(albedo:(1.0,0.2,0.1,1.0))").expect("a hand-written description");
        let want = MaterialDesc {
            albedo: gizmo_math::Vec4::new(1.0, 0.2, 0.1, 1.0),
            ..Default::default()
        };
        assert_eq!(red, want);

        let full = MaterialDesc {
            roughness: 0.9,
            reflectance: 0.08,
            ..Default::default()
        };
        let text = ron::to_string(&full).expect("writes");
        assert_eq!(ron::from_str::<MaterialDesc>(&text).expect("reads"), full);
    }
}
