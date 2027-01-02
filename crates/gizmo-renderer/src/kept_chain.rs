//! **A texture in a file as the GPU takes it**: its whole mip chain, level after level, read from the level
//! asked for down. Nothing is decoded, made smaller or compressed on the way, and no more of the file is read
//! than is used, so a game can put a surface's finer levels in and out as it is walked past.
//!
//! The name says what the file holds: `…_<width>x<height>_<s>.bc7`, BC7 blocks, `s` 1 for a colour (sRGB) and
//! 0 for data; `….ham` the same of plain RGBA8 texels. A material names it with how many levels to leave out:
//! `wall_2048x2048_1.bc7@1` is the wall at 1024 texels a side.

use std::io::{Error, ErrorKind, Read, Result, Seek, SeekFrom};

/// The file and the levels left out of a texture's name that is a kept chain's.
pub(crate) fn named(name: &str) -> Option<(&str, u32)> {
    let (file, skip) = name.rsplit_once('@')?;
    let skip = skip.parse().ok()?;
    (file.ends_with(".bc7") || file.ends_with(".ham")).then_some((file, skip))
}

/// What a file's name says it holds.
#[derive(Debug, PartialEq, Clone, Copy)]
struct Chain {
    width: u32,
    height: u32,
    srgb: bool,
    /// Blocks of 4 × 4 texels in 16 bytes, or texels in 4.
    blocks: bool,
}

impl Chain {
    fn of(path: &str) -> Option<Self> {
        let (stem, kind) = path.rsplit_once('.')?;
        let mut parts = stem.rsplit('_');
        let srgb = parts.next()? == "1";
        let (width, height) = parts.next()?.split_once('x')?;
        let (width, height) = (width.parse().ok()?, height.parse().ok()?);
        let chain = Self {
            width,
            height,
            srgb,
            blocks: kind == "bc7",
        };
        let whole = !chain.blocks || (width % 4 == 0 && height % 4 == 0);
        (width > 0 && height > 0 && whole).then_some(chain)
    }

    fn levels(self) -> u32 {
        crate::texture_quality::mip_level_count(self.width, self.height)
    }

    /// Across and down `level`, in blocks or texels.
    fn units(self, level: u32) -> (u32, u32) {
        let side = if self.blocks { 4 } else { 1 };
        let at = |size: u32| (size >> level).max(1).div_ceil(side);
        (at(self.width), at(self.height))
    }

    fn unit_bytes(self) -> u32 {
        if self.blocks {
            16
        } else {
            4
        }
    }

    fn bytes(self, level: u32) -> u64 {
        let (across, down) = self.units(level);
        u64::from(across) * u64::from(down) * u64::from(self.unit_bytes())
    }

    fn format(self) -> wgpu::TextureFormat {
        match (self.blocks, self.srgb) {
            (true, true) => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
            (true, false) => wgpu::TextureFormat::Bc7RgbaUnorm,
            (false, true) => wgpu::TextureFormat::Rgba8UnormSrgb,
            (false, false) => wgpu::TextureFormat::Rgba8Unorm,
        }
    }

    /// How many of its levels may be left out: what is left of blocks is whole blocks at its largest.
    fn skipped(self, skip: u32) -> u32 {
        let fits = |skip: u32| {
            !self.blocks
                || ((self.width >> skip).is_multiple_of(4)
                    && (self.height >> skip).is_multiple_of(4)
                    && (self.width >> skip) > 0
                    && (self.height >> skip) > 0)
        };
        (0..=skip.min(self.levels() - 1))
            .rev()
            .find(|&skip| fits(skip))
            .unwrap_or(0)
    }
}

/// The chain in `path` from its `skip`th level down, as a texture.
pub(crate) fn load(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    path: &str,
    skip: u32,
) -> Result<wgpu::TextureView> {
    let chain = Chain::of(path)
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "not a kept mip chain's name"))?;
    let read = device
        .features()
        .contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
    if chain.blocks && !read {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "this device reads no BC7",
        ));
    }
    let (levels, skip) = (chain.levels(), chain.skipped(skip));
    let mut file = std::fs::File::open(path)?;
    file.seek(SeekFrom::Start((0..skip).map(|l| chain.bytes(l)).sum()))?;
    let mut data = vec![0u8; (skip..levels).map(|l| chain.bytes(l)).sum::<u64>() as usize];
    file.read_exact(&mut data)?;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(path),
        size: wgpu::Extent3d {
            width: (chain.width >> skip).max(1),
            height: (chain.height >> skip).max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: levels - skip,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: chain.format(),
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let side = if chain.blocks { 4 } else { 1 };
    let mut at = 0;
    for level in skip..levels {
        let ((across, down), len) = (chain.units(level), chain.bytes(level) as usize);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: level - skip,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &data[at..at + len],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(across * chain.unit_bytes()),
                rows_per_image: None,
            },
            // (a level smaller than a block is copied as the whole block it is kept in)
            wgpu::Extent3d {
                width: across * side,
                height: down * side,
                depth_or_array_layers: 1,
            },
        );
        at += len;
    }
    Ok(texture.create_view(&wgpu::TextureViewDescriptor::default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_says_what_the_file_holds() {
        assert_eq!(named("a/b_8x8_1.bc7@2"), Some(("a/b_8x8_1.bc7", 2)));
        assert_eq!(named("a/b_8x8_0.ham@0"), Some(("a/b_8x8_0.ham", 0)));
        for other in ["b_8x8_1.bc7", "me@home.png", "b_8x8_1.bc7@x", "a.png@1"] {
            assert_eq!(named(other), None, "{other}");
        }
        let wall = Chain::of("x/wall_16x8_1.bc7").unwrap();
        assert!(wall.srgb && wall.blocks);
        assert_eq!(wall.levels(), 5);
        let bytes: Vec<u64> = (0..5).map(|l| wall.bytes(l)).collect();
        assert_eq!(bytes, [128, 32, 16, 16, 16]);
        for bad in [
            "wall.bc7",
            "wall_16_1.bc7",
            "wall_0x8_1.ham",
            "w_10x8_1.bc7",
        ] {
            assert_eq!(Chain::of(bad), None, "{bad}");
        }
    }

    /// Blocks are never left at a size that is not whole blocks; plain texels go down to one.
    #[test]
    fn no_more_levels_are_left_out_than_leave_a_texture() {
        let skipped = |name: &str, skip| Chain::of(name).unwrap().skipped(skip);
        assert_eq!(skipped("w_16x8_1.bc7", 1), 1);
        assert_eq!(skipped("w_16x8_1.bc7", 9), 1);
        assert_eq!(skipped("w_16x8_1.ham", 9), 4);
    }
}
