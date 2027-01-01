//! glTF image handling — RGBA8 conversion, sRGB-vs-linear classification, and GPU upload.
//! Extracted verbatim from `loaders.rs` (pure move). `GpuImage`/`upload_gltf_images`/
//! `classify_gltf_image_srgb` are consumed by `material.rs` + `load_gltf_from_import`.
//! Self-contained: only `gltf`/`wgpu`/`tracing` (no `use super::*`).

use std::borrow::Cow;

use crate::asset::pace::Pace;
use crate::block_compress::Texels;

/// What is hashed or sent to the GPU of an image in one part, about: under a millisecond of either.
const PIECE: usize = 2 << 20;

fn convert_image_to_rgba8<'a>(
    image: &'a gltf::image::Data,
    idx: usize,
    file_path: &str,
) -> Cow<'a, [u8]> {
    let (w, h) = (image.width as usize, image.height as usize);
    let pixel_count = w * h;

    Cow::Owned(match image.format {
        gltf::image::Format::R8G8B8A8 => {
            // Already in the right format: as it is.
            // Guard against truncated data so write_texture can't panic.
            let expected = pixel_count * 4;
            if image.pixels.len() >= expected {
                return Cow::Borrowed(&image.pixels[..expected]);
            } else {
                // Pad with opaque black.
                let mut out = image.pixels.clone();
                out.resize(expected, 255);
                out
            }
        }

        gltf::image::Format::R8G8B8 => {
            // Drop the boundary check: chunks_exact only yields complete 3-byte chunks,
            // silently ignoring a trailing 1 or 2 bytes. A trailing partial pixel is
            // a malformed file; padding it to opaque black is the safest recovery.
            let mut out = Vec::with_capacity(pixel_count * 4);
            for chunk in image.pixels.as_chunks::<3>().0 {
                out.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
            // Pad if the source was shorter than expected.
            out.resize(pixel_count * 4, 255);
            out
        }

        gltf::image::Format::R8G8 => {
            // glTF R8G8 = two independent channels (Red, Green) — NOT luminance+alpha.
            // Map R→R, G→G, B=0, A=opaque. (Previously broadcast R into RGB and put
            // G into alpha, losing the green channel.)
            let mut out = Vec::with_capacity(pixel_count * 4);
            for chunk in image.pixels.as_chunks::<2>().0 {
                out.extend_from_slice(&[chunk[0], chunk[1], 0, 255]);
            }
            out.resize(pixel_count * 4, 255);
            out
        }

        gltf::image::Format::R8 => {
            // Single-channel luminance: replicate to RGB, full alpha.
            let mut out = Vec::with_capacity(pixel_count * 4);
            for &lum in &image.pixels {
                out.extend_from_slice(&[lum, lum, lum, 255]);
            }
            out.resize(pixel_count * 4, 255);
            out
        }

        unknown => {
            tracing::error!(
                "[GLTF WARN] Unknown pixel format {unknown:?} on image {idx} in '{file_path}'. \
                 Falling back to RGBA8 with clamped copy."
            );
            let expected = pixel_count * 4;
            // Opaque black canvas — copy whatever bytes we have.
            let mut out = vec![0u8; expected];
            // Set alpha channel of every pixel to 255 (opaque).
            for px in 0..pixel_count {
                out[px * 4 + 3] = 255;
            }
            let copy_len = image.pixels.len().min(expected);
            out[..copy_len].copy_from_slice(&image.pixels[..copy_len]);
            out
        }
    })
}

/// A GPU-resident glTF image.  Holds the [`wgpu::Texture`] alongside its view so
/// the texture outlives every material bind group that references the view. A clone is the same
/// texture: what two files with the same image share ([`GltfImageKey`]).
#[derive(Clone)]
pub(crate) struct GpuImage {
    // Kept alive so views remain valid; not read directly.
    #[allow(dead_code)]
    texture: wgpu::Texture,
    pub(crate) view: wgpu::TextureView,
}

/// Decide, per image index, whether it must be uploaded as sRGB.
///
/// Base-colour and emissive textures are colour data (sRGB); normal,
/// metallic-roughness and occlusion textures are linear data and must NOT be
/// gamma-decoded.  An image used as a colour map anywhere wins the sRGB vote.
pub(super) fn classify_gltf_image_srgb(document: &gltf::Document, num_images: usize) -> Vec<bool> {
    let mut is_srgb = vec![false; num_images];
    let mut mark = |idx: usize| {
        if idx < is_srgb.len() {
            is_srgb[idx] = true;
        }
    };
    for material in document.materials() {
        let pbr = material.pbr_metallic_roughness();
        if let Some(ti) = pbr.base_color_texture() {
            mark(ti.texture().source().index());
        }
        if let Some(ti) = material.emissive_texture() {
            mark(ti.texture().source().index());
        }
    }
    is_srgb
}

/// Whether each image is a normal map and nothing else.
pub(super) fn gltf_normal_maps(document: &gltf::Document, num_images: usize) -> Vec<bool> {
    let (mut normal, mut other) = (vec![false; num_images], vec![false; num_images]);
    let mark = |of: &mut Vec<bool>, texture: gltf::Texture| {
        if let Some(seen) = of.get_mut(texture.source().index()) {
            *seen = true;
        }
    };
    for material in document.materials() {
        let pbr = material.pbr_metallic_roughness();
        let others = [
            pbr.base_color_texture().map(|t| t.texture()),
            pbr.metallic_roughness_texture().map(|t| t.texture()),
            material.emissive_texture().map(|t| t.texture()),
            material.occlusion_texture().map(|t| t.texture()),
        ];
        others
            .into_iter()
            .flatten()
            .for_each(|t| mark(&mut other, t));
        if let Some(t) = material.normal_texture() {
            mark(&mut normal, t.texture());
        }
    }
    normal.iter().zip(other).map(|(n, o)| *n && !o).collect()
}

/// Whether a texture of the file is magnified to its texels' squares (`NEAREST`): pixel art, of which every
/// texel is seen.
pub(super) fn wants_its_texels(document: &gltf::Document) -> bool {
    document
        .textures()
        .any(|t| t.sampler().mag_filter() == Some(gltf::texture::MagFilter::Nearest))
}

/// What makes two glTF images one texture: the same pixels (a 128-bit hash of them as RGBA8), the
/// same size, read in the same colour space. Files exported from one pipeline embed the same
/// atlas each (a game's palette, 1024² — 5.6 MB on the GPU with its mips, per file loaded, until
/// 2026-12-08); keyed so, they share one upload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct GltfImageKey {
    pixels: [u64; 2],
    width: u32,
    height: u32,
    srgb: bool,
    texels: Texels,
}

/// Two independent FxHash-style passes over the bytes as words: not a cryptographic hash — no file
/// is out to collide with another — but 128 bits, so two different images of a game's few hundred
/// never share one by chance. About 0.5 ms for a 1024² image.
async fn pixels_hash(bytes: &[u8], pace: &Pace) -> [u64; 2] {
    const K: [u64; 2] = [0x517c_c1b7_2722_0a95, 0x9e37_79b9_7f4a_7c15];
    let mut h = [bytes.len() as u64, !(bytes.len() as u64)];
    let mut mix = |w: u64| {
        h[0] = (h[0].rotate_left(5) ^ w).wrapping_mul(K[0]);
        h[1] = (h[1].rotate_left(23) ^ w.rotate_left(32)).wrapping_mul(K[1]);
    };
    let (words, rest) = bytes.as_chunks::<8>();
    for piece in words.chunks(PIECE / 8) {
        for word in piece {
            mix(u64::from_le_bytes(*word));
        }
        pace.rest().await;
    }
    let mut tail = [0u8; 8];
    tail[..rest.len()].copy_from_slice(rest);
    mix(u64::from_le_bytes(tail));
    h
}

/// Upload every glTF image to the GPU with the correct colour space, returning
/// index-aligned [`GpuImage`]s. An image already in `shared` — the same pixels, size and colour
/// space, from any file loaded before — is that texture, not uploaded again; a new one is added.
pub(super) async fn upload_gltf_images(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    file_path: &str,
    images: &[gltf::image::Data],
    srgb_flags: &[bool],
    normal_maps: &[bool],
    shared: &mut std::collections::HashMap<GltfImageKey, GpuImage>,
    compressor: Option<&crate::block_compress::BlockCompressor>,
    pace: &Pace,
) -> Vec<GpuImage> {
    let mut out = Vec::with_capacity(images.len());
    let mut reused = 0usize;

    // Bütün dosyanın mip blit'leri TEK komut tamponunda toplanıyor, ve blitter'lar (dolayısıyla
    // pipeline derlemeleri) format başına BİR kez kuruluyor. Doku başına encoder + pipeline,
    // yüzlerce dokulu bir sahnede yükleme süresinin kendisi olurdu.
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("glTF mipmap encoder"),
    });
    let mut srgb_blitter: Option<crate::texture_quality::MipmapBlitter> = None;
    let mut linear_blitter: Option<crate::texture_quality::MipmapBlitter> = None;
    let mut recorded_any = false;
    // What is compressed is uploaded into one texture of its size and format, over and over, rather than each
    // into its own: those, let go between the ones that stay, left the GPU's memory half holes.
    let mut upload: std::collections::HashMap<_, wgpu::Texture> = std::collections::HashMap::new();

    for (i, image) in images.iter().enumerate() {
        pace.rest().await;
        let (width, height) = (image.width, image.height);
        let rgba = convert_image_to_rgba8(image, i, file_path);
        pace.rest().await;

        let texture_size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };

        let srgb = srgb_flags.get(i).copied().unwrap_or(true);
        let texels = match compressor {
            None => Texels::Exact,
            Some(_) if normal_maps.get(i) == Some(&true) => Texels::Normals,
            Some(_) => Texels::Colours,
        };
        let key = GltfImageKey {
            texels,
            pixels: pixels_hash(&rgba, pace).await,
            width,
            height,
            srgb,
        };
        if let Some(known) = shared.get(&key) {
            out.push(known.clone());
            reused += 1;
            continue;
        }
        let format = if srgb {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };

        let mip_level_count = crate::texture_quality::mip_level_count(width, height);

        let create = || {
            device.create_texture(&wgpu::TextureDescriptor {
                size: texture_size,
                mip_level_count,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                // (a test reads it back)
                usage: match cfg!(test) {
                    true => {
                        crate::texture_quality::MIPPED_TEXTURE_USAGE | wgpu::TextureUsages::COPY_SRC
                    }
                    false => crate::texture_quality::MIPPED_TEXTURE_USAGE,
                },
                label: Some(&format!("{file_path}_tex_{i}")),
                view_formats: &[],
            })
        };
        let compressor =
            compressor.filter(|_| crate::block_compress::BlockCompressor::takes(width, height));
        let texture = match compressor {
            Some(_) => upload
                .entry((width, height, format))
                .or_insert_with(create)
                .clone(),
            None => create(),
        };

        let row = 4 * width as usize;
        let rows = (PIECE / row.max(1)).max(1);
        for (k, piece) in rgba.chunks((rows * row).max(1)).enumerate() {
            if k > 0 {
                pace.rest().await;
            }
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: (k * rows) as u32,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                piece,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * width),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width,
                    height: (piece.len() / row) as u32,
                    depth_or_array_layers: 1,
                },
            );
        }

        if mip_level_count > 1 {
            let blitter = if format == wgpu::TextureFormat::Rgba8UnormSrgb {
                &mut srgb_blitter
            } else {
                &mut linear_blitter
            };
            blitter
                .get_or_insert_with(|| crate::texture_quality::MipmapBlitter::new(device, format))
                .record(device, &mut encoder, &texture, mip_level_count);
            recorded_any = true;
        }
        let compressed = compressor.and_then(|c| {
            let label = format!("{file_path}_tex_{i}");
            c.compress(device, &mut encoder, &texture, texels, &label)
        });
        let texture = match compressed {
            Some(held) => {
                // (Now: the next image is written where this one was.)
                let next = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("glTF mipmap encoder"),
                });
                queue.submit(Some(std::mem::replace(&mut encoder, next).finish()));
                recorded_any = false;
                held
            }
            None => texture,
        };

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let image = GpuImage { texture, view };
        shared.insert(key, image.clone());
        out.push(image);
    }
    if reused > 0 {
        tracing::debug!(
            file = file_path,
            reused,
            of = images.len(),
            "glTF images shared with files loaded before"
        );
    }

    // Boş bir komut tamponunu submit etmek zararsız ama gereksiz; 1×1 doku dizilerinde
    // (mip zinciri yok) hiç iş kaydedilmemiş oluyor.
    if recorded_any {
        queue.submit(Some(encoder.finish()));
        tracing::debug!(
            images = out.len(),
            "[Asset] glTF doku mip zincirleri üretildi"
        );
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset::pace::at_once;

    fn image(pixel: [u8; 4]) -> gltf::image::Data {
        gltf::image::Data {
            pixels: pixel.repeat(16 * 16),
            format: gltf::image::Format::R8G8B8A8,
            width: 16,
            height: 16,
        }
    }

    /// Two files embedding the same atlas — what every model of a game's pipeline does — upload it
    /// once: the second file's image is the first's texture. A different image, or the same read
    /// in the other colour space, is a texture of its own.
    #[test]
    fn the_same_image_in_two_files_is_uploaded_once() {
        let _gpu = crate::test_gpu::gpu_lock();
        let Some((device, queue)) = pollster::block_on(crate::test_gpu::headless_device()) else {
            eprintln!("no usable GPU adapter; skipping");
            return;
        };
        let (atlas, other) = (image([200, 120, 40, 255]), image([10, 20, 30, 255]));
        let mut shared = std::collections::HashMap::new();
        at_once(upload_gltf_images(
            &device,
            &queue,
            "house.glb",
            std::slice::from_ref(&atlas),
            &[true],
            &[],
            &mut shared,
            None,
            &Pace::default(),
        ));
        assert_eq!(shared.len(), 1);
        let second = at_once(upload_gltf_images(
            &device,
            &queue,
            "barracks.glb",
            &[atlas.clone(), other],
            &[true, true],
            &[],
            &mut shared,
            None,
            &Pace::default(),
        ));
        assert_eq!(
            (second.len(), shared.len()),
            (2, 2),
            "the atlas again, and one new image"
        );
        at_once(upload_gltf_images(
            &device,
            &queue,
            "normals.glb",
            &[atlas],
            &[false],
            &[],
            &mut shared,
            None,
            &Pace::default(),
        ));
        assert_eq!(
            shared.len(),
            3,
            "the same pixels read as linear data are another texture"
        );
    }

    /// An image of more than one [`PIECE`], sent a few rows at a time, is on the GPU row for row as it was; and
    /// taken in as many slices as it has parts, it is the same texture.
    #[test]
    fn a_large_image_sent_in_pieces_arrives_whole() {
        let _gpu = crate::test_gpu::gpu_lock();
        let Some((device, queue)) = pollster::block_on(crate::test_gpu::headless_device()) else {
            eprintln!("no usable GPU adapter; skipping");
            return;
        };
        // (rows of 4 KB, which a copy to a buffer wants in multiples of 256 bytes)
        let (width, height) = (1024u32, 1111u32);
        let pixels: Vec<u8> = (0..width * height)
            .flat_map(|i| (i.wrapping_mul(2_654_435_761)).to_le_bytes())
            .collect();
        assert!(pixels.len() > 2 * PIECE);
        let large = gltf::image::Data {
            pixels: pixels.clone(),
            format: gltf::image::Format::R8G8B8A8,
            width,
            height,
        };
        let mut shared = std::collections::HashMap::new();
        let images = std::slice::from_ref(&large);
        let pace = Pace::sliced();
        let mut slices = 1;
        let sent = {
            let mut work = std::pin::pin!(upload_gltf_images(
                &device,
                &queue,
                "large.glb",
                images,
                &[false],
                &[],
                &mut shared,
                None,
                &pace,
            ));
            loop {
                let none = std::time::Duration::ZERO;
                if let Some(sent) = crate::asset::pace::slice(work.as_mut(), &pace, none) {
                    break sent;
                }
                slices += 1;
            }
        };
        assert!(slices > 6, "all of it in {slices} slices");
        let again = at_once(upload_gltf_images(
            &device,
            &queue,
            "again.glb",
            images,
            &[false],
            &[],
            &mut shared,
            None,
            &Pace::default(),
        ));
        assert_eq!((again.len(), shared.len()), (1, 1));

        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: pixels.len() as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            sent[0].texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * width),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let drawn = buffer.slice(..).get_mapped_range().expect("mapped");
        assert!(drawn[..] == pixels[..], "rows are missing or moved");
    }

    #[test]
    fn the_hash_tells_one_texel_apart() {
        let pixels_hash = |bytes: &[u8]| at_once(super::pixels_hash(bytes, &Pace::default()));
        let a = image([1, 2, 3, 4]);
        let mut b = a.pixels.clone();
        b[777] ^= 1;
        assert_ne!(pixels_hash(&a.pixels), pixels_hash(&b));
        assert_eq!(pixels_hash(&a.pixels), pixels_hash(&a.pixels.clone()));
        assert_ne!(
            pixels_hash(&[0; 7]),
            pixels_hash(&[0; 8]),
            "the length counts"
        );
    }
}
