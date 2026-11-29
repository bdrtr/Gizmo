//! The UI's frosted glass: what is behind a box that asks for it (`gizmo_ui::BackdropBlur`, CSS's
//! `backdrop-filter: blur(…)`), blurred, under the box's own fill.
//!
//! Right before the first frosted box of each overlay layer, what is on the output so far — the scene, the
//! layers already drawn and the backgrounds before it in its layer, as a page's `backdrop-filter` sees
//! everything painted before the element — is
//! copied out and blurred — its standard deviation the largest asked for this frame, in output pixels as
//! CSS's is — and that layer's frosted boxes sample it where they stand.
//!
//! The blur is a separable Gaussian on a copy halved until the deviation is at most
//! [`MAX_SIGMA_TEXELS`] of its own texels (each halving one linear tap, a 2 × 2 average): the 10 px of
//! a frosted panel at a quarter of the size, a 2.5-texel Gaussian, 17 taps a pass. It was one Gaussian
//! straight across the full-size copy into a half-size target and back down it — 61 taps, then 31, a
//! pixel — and on a phone (Adreno 618, 2307 × 1080, Aevum's HUD: several frosted layers) that was 64
//! of a 113 ms frame, measured 2026-11-29; the glass is a low-frequency picture and loses nothing seen. An output that cannot be copied from (no `COPY_SRC`) gets no blur: its boxes are drawn as
//! plain ones.

/// The most a blur's standard deviation may be in the texels it runs on: past it the copy is halved again.
pub(crate) const MAX_SIGMA_TEXELS: f32 = 2.5;

/// How many times a frame is halved before blurring it by `sigma` of its pixels: at least once (the blur
/// always ran at half size), then while the deviation exceeds [`MAX_SIGMA_TEXELS`] and the result stays
/// at least 16 pixels on its short side.
pub(crate) fn halvings(sigma: f32, size: [u32; 2]) -> u32 {
    let mut n = 1;
    while sigma / (1u32 << n) as f32 > MAX_SIGMA_TEXELS && size[0].min(size[1]) >> (n + 1) >= 16 {
        n += 1;
    }
    n
}

type Target = (wgpu::Texture, wgpu::TextureView);

/// The copy of the frame, the halved targets and the blur's second target at the smallest size.
pub(crate) struct Backdrop {
    /// `(full size, format, halvings)` of the targets below, rebuilt when the output's or the blur's differ.
    key: Option<([u32; 2], wgpu::TextureFormat, u32)>,
    copy: Option<Target>,
    /// Each a half of the one before, the first a half of the copy.
    halves: Vec<Target>,
    /// The blur's second target, the size of the last half; the finished blur is back in that half.
    spare: Option<Target>,
}

impl Backdrop {
    pub(crate) fn new() -> Self {
        Self { key: None, copy: None, halves: Vec::new(), spare: None }
    }

    /// The blurred frame [`record`](Self::record) last made.
    pub(crate) fn blurred(&self) -> Option<&wgpu::TextureView> {
        self.halves.last().map(|h| &h.1)
    }

    /// Copies `output` and blurs it by `sigma` output pixels ([`blurred`](Self::blurred)). False when the
    /// output cannot be copied from.
    pub(crate) fn record(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, blur: &mut crate::ui_blur::Blur, output: &wgpu::Texture, sigma: f32) -> bool {
        if !output.usage().contains(wgpu::TextureUsages::COPY_SRC) || output.dimension() != wgpu::TextureDimension::D2 {
            return false;
        }
        let size = [output.width(), output.height()];
        let levels = halvings(sigma, size);
        let key = (size, output.format(), levels);
        if self.key != Some(key) {
            let make = |w: u32, h: u32, format: wgpu::TextureFormat, usage: wgpu::TextureUsages, label: &str| {
                let t = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                });
                let v = t.create_view(&wgpu::TextureViewDescriptor::default());
                (t, v)
            };
            self.copy = Some(make(size[0], size[1], output.format(), wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING, "Backdrop Copy"));
            let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
            let (mut w, mut h) = (size[0], size[1]);
            self.halves = (0..levels)
                .map(|_| {
                    (w, h) = (w.div_ceil(2), h.div_ceil(2));
                    make(w, h, wgpu::TextureFormat::Rgba16Float, usage, "Backdrop Half")
                })
                .collect();
            self.spare = Some(make(w, h, wgpu::TextureFormat::Rgba16Float, usage, "Backdrop Blur"));
            self.key = Some(key);
        }
        let (Some(copy), Some(spare), Some(last)) = (self.copy.as_ref(), self.spare.as_ref(), self.halves.last()) else { return false };
        encoder.copy_texture_to_texture(
            output.as_image_copy(),
            copy.0.as_image_copy(),
            wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        );
        // Halved, one linear tap a pixel each time; then across the last half into the spare and down it back.
        let mut src = &copy.1;
        for half in &self.halves {
            blur.pass(device, queue, encoder, src, &half.1, [0.0, 0.0], 0.0, None);
            src = &half.1;
        }
        let (w, h) = (last.0.width() as f32, last.0.height() as f32);
        let s = sigma / (1u32 << levels) as f32;
        blur.pass(device, queue, encoder, &last.1, &spare.1, [1.0 / w, 0.0], s, None);
        blur.pass(device, queue, encoder, &spare.1, &last.1, [0.0, 1.0 / h], s, None);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame is halved at least once, then until the blur's deviation fits in [`MAX_SIGMA_TEXELS`] of its
    /// texels — unless that would leave fewer than 16 pixels on the short side.
    #[test]
    fn a_wider_blur_runs_on_a_smaller_copy() {
        let hd = [2307, 1080];
        assert_eq!(halvings(2.0, hd), 1);
        assert_eq!(halvings(5.0, hd), 1);
        assert_eq!(halvings(10.0, hd), 2, "a frosted panel's 10 px: a quarter, 2.5 texels");
        assert_eq!(halvings(40.0, hd), 4);
        assert_eq!(halvings(40.0, [128, 64]), 2, "a small frame stops at 16 px on its short side");
        for sigma in [1.0, 10.0, 30.0] {
            let n = halvings(sigma, hd);
            assert!(sigma / (1u32 << n) as f32 <= MAX_SIGMA_TEXELS);
        }
    }
}
