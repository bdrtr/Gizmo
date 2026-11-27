//! The UI's frosted glass: what is behind a box that asks for it (`gizmo_ui::BackdropBlur`, CSS's
//! `backdrop-filter: blur(…)`), blurred, under the box's own fill.
//!
//! Right before the first frosted box of each overlay layer, what is on the output so far — the scene, the
//! layers already drawn and the backgrounds before it in its layer, as a page's `backdrop-filter` sees
//! everything painted before the element — is
//! copied out and blurred — a separable Gaussian at half resolution, its standard deviation the largest
//! asked for this frame, in output pixels as CSS's is — and that layer's frosted boxes sample it where
//! they stand. An output that cannot be copied from (no `COPY_SRC`) gets no blur: its boxes are drawn as
//! plain ones.

/// The copy of the frame and the two half-resolution blur targets.
pub(crate) struct Backdrop {
    /// `(full size, format)` of the targets below, rebuilt when the output's differ.
    key: Option<([u32; 2], wgpu::TextureFormat)>,
    copy: Option<(wgpu::Texture, wgpu::TextureView)>,
    half: Option<[(wgpu::Texture, wgpu::TextureView); 2]>,
}

impl Backdrop {
    pub(crate) fn new() -> Self {
        Self { key: None, copy: None, half: None }
    }

    /// The blurred frame [`record`](Self::record) last made.
    pub(crate) fn blurred(&self) -> Option<&wgpu::TextureView> {
        self.half.as_ref().map(|h| &h[1].1)
    }

    /// Copies `output` and blurs it by `sigma` output pixels ([`blurred`](Self::blurred)). False when the
    /// output cannot be copied from.
    pub(crate) fn record(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, blur: &mut crate::ui_blur::Blur, output: &wgpu::Texture, sigma: f32) -> bool {
        if !output.usage().contains(wgpu::TextureUsages::COPY_SRC) || output.dimension() != wgpu::TextureDimension::D2 {
            return false;
        }
        let size = [output.width(), output.height()];
        let key = (size, output.format());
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
            let (hw, hh) = (size[0].div_ceil(2), size[1].div_ceil(2));
            let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
            self.half = Some([make(hw, hh, wgpu::TextureFormat::Rgba16Float, usage, "Backdrop Blur A"), make(hw, hh, wgpu::TextureFormat::Rgba16Float, usage, "Backdrop Blur B")]);
            self.key = Some(key);
        }
        let (Some(copy), Some(half)) = (self.copy.as_ref(), self.half.as_ref()) else { return false };
        encoder.copy_texture_to_texture(
            output.as_image_copy(),
            copy.0.as_image_copy(),
            wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        );
        // Across the full-size copy into A (a half-size target: the filter averages pairs), then down A into B;
        // the deviation in each pass's own texels.
        let hh = half[0].0.height() as f32;
        let passes = [(&copy.1, &half[0].1, [1.0 / size[0] as f32, 0.0], sigma), (&half[0].1, &half[1].1, [0.0, 1.0 / hh], sigma * 0.5)];
        for (src, dst, step, s) in passes {
            blur.pass(device, queue, encoder, src, dst, step, s, None);
        }
        true
    }
}
