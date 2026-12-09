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
//! a frosted panel at a quarter of the size, a 2.5-texel Gaussian, 17 taps a pass. The first halving reads the
//! output itself where it can be sampled (`TEXTURE_BINDING`; a window's surface asks for it where offered), and
//! a copy of it only where it cannot: a full-size copy per frosted layer was 10 MB read and 10 MB written of a
//! phone's frame, each time. It was one Gaussian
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

/// Where each pass of a blur over `bounds` (a layer's frosted boxes, `[left, top, right, bottom]` as fractions of
/// the frame) writes: a scissor `[x, y, w, h]` for each of the `levels` halvings, the first a half of `size`, and
/// last the one both blur passes share, at the size of the last half.
///
/// The frosted boxes read the blur inside `bounds` alone, so it is made there and as far around it as that
/// reads: a box's pixel reads the finished blur where it stands; the blur reads `3 sigma` texels each way of
/// the last half (`sigma` its deviation there) across two passes; each halving reads the texels under its own.
/// So the region is `bounds` at the last half, widened by two blur reaches and a texel for the rounding, and
/// at each larger half the same region doubled. Outside it the targets stay cleared and nothing reads them.
/// A panel covers a few tenths of a HUD: on a phone the blur ran over the whole frame for each frosted layer.
pub(crate) fn regions(size: [u32; 2], levels: u32, sigma: f32, bounds: [f32; 4]) -> Vec<[u32; 4]> {
    let dims = |level: u32| {
        let (mut w, mut h) = (size[0], size[1]);
        for _ in 0..level {
            (w, h) = (w.div_ceil(2), h.div_ceil(2));
        }
        (w.max(1), h.max(1))
    };
    let (w, h) = dims(levels);
    let reach = 2 * ((3.0 * sigma.max(0.0)).ceil() as u32 + 1) + 1;
    let at = |f: f32, n: u32| (f.clamp(0.0, 1.0) * n as f32) as i64;
    let last = [
        at(bounds[0], w).saturating_sub(reach as i64).max(0) as u32,
        at(bounds[1], h).saturating_sub(reach as i64).max(0) as u32,
        ((bounds[2].clamp(0.0, 1.0) * w as f32).ceil() as u32 + reach).min(w),
        ((bounds[3].clamp(0.0, 1.0) * h as f32).ceil() as u32 + reach).min(h),
    ];
    let scissor = |level: u32| {
        let (lw, lh) = dims(level);
        let k = 1u32 << (levels - level);
        let (x0, y0) = ((last[0] * k).min(lw), (last[1] * k).min(lh));
        let (x1, y1) = ((last[2] * k).min(lw), (last[3] * k).min(lh));
        [x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)]
    };
    (1..=levels)
        .map(scissor)
        .chain(std::iter::once(scissor(levels)))
        .collect()
}

type Target = (wgpu::Texture, wgpu::TextureView);

/// The copy of the frame, the halved targets and the blur's second target at the smallest size.
pub(crate) struct Backdrop {
    /// `(full size, format, halvings)` of the targets below, rebuilt when the output's or the blur's differ.
    key: Option<([u32; 2], wgpu::TextureFormat, u32)>,
    /// The output's copy, for an output that cannot be sampled (no `TEXTURE_BINDING`).
    copy: Option<Target>,
    /// Each a half of the one before, the first a half of the copy.
    halves: Vec<Target>,
    /// The blur's second target, the size of the last half; the finished blur is back in that half.
    spare: Option<Target>,
}

impl Backdrop {
    pub(crate) fn new() -> Self {
        Self {
            key: None,
            copy: None,
            halves: Vec::new(),
            spare: None,
        }
    }

    /// The blurred frame [`record`](Self::record) last made.
    pub(crate) fn blurred(&self) -> Option<&wgpu::TextureView> {
        self.halves.last().map(|h| &h.1)
    }

    /// Blurs `output` by `sigma` output pixels ([`blurred`](Self::blurred)): read where it is when it can be
    /// sampled, from a copy when it can only be copied — made only where boxes over `bounds` read it
    /// ([`regions`]). False when it can be neither.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        blur: &mut crate::ui_blur::Blur,
        output: &wgpu::Texture,
        sigma: f32,
        bounds: [f32; 4],
    ) -> bool {
        let sampled = output
            .usage()
            .contains(wgpu::TextureUsages::TEXTURE_BINDING);
        if !(sampled || output.usage().contains(wgpu::TextureUsages::COPY_SRC))
            || output.dimension() != wgpu::TextureDimension::D2
        {
            return false;
        }
        let size = [output.width(), output.height()];
        let levels = halvings(sigma, size);
        let key = (size, output.format(), levels);
        if sampled {
            self.copy = None;
        }
        if self.key != Some(key) || (!sampled && self.copy.is_none()) {
            let make = |w: u32,
                        h: u32,
                        format: wgpu::TextureFormat,
                        usage: wgpu::TextureUsages,
                        label: &str| {
                let t = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: w.max(1),
                        height: h.max(1),
                        depth_or_array_layers: 1,
                    },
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
            self.copy = (!sampled).then(|| {
                make(
                    size[0],
                    size[1],
                    output.format(),
                    wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                    "Backdrop Copy",
                )
            });
            let usage =
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
            let (mut w, mut h) = (size[0], size[1]);
            self.halves = (0..levels)
                .map(|_| {
                    (w, h) = (w.div_ceil(2), h.div_ceil(2));
                    make(
                        w,
                        h,
                        wgpu::TextureFormat::Rgba16Float,
                        usage,
                        "Backdrop Half",
                    )
                })
                .collect();
            self.spare = Some(make(
                w,
                h,
                wgpu::TextureFormat::Rgba16Float,
                usage,
                "Backdrop Blur",
            ));
            self.key = Some(key);
        }
        let (Some(spare), Some(last)) = (self.spare.as_ref(), self.halves.last()) else {
            return false;
        };
        let read = if sampled {
            output.create_view(&wgpu::TextureViewDescriptor::default())
        } else {
            let Some(copy) = self.copy.as_ref() else {
                return false;
            };
            encoder.copy_texture_to_texture(
                output.as_image_copy(),
                copy.0.as_image_copy(),
                wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
            );
            copy.1.clone()
        };
        // Halved, one linear tap a pixel each time; then across the last half into the spare and down it back.
        let s = sigma / (1u32 << levels) as f32;
        let scissors = regions(size, levels, s, bounds);
        if scissors.iter().any(|r| r[2] == 0 || r[3] == 0) {
            return false;
        }
        let mut src = &read;
        for (half, scissor) in self.halves.iter().zip(&scissors) {
            blur.pass(
                device,
                queue,
                encoder,
                src,
                &half.1,
                [0.0, 0.0],
                0.0,
                Some(*scissor),
            );
            src = &half.1;
        }
        let (w, h) = (last.0.width() as f32, last.0.height() as f32);
        let region = scissors.last().copied();
        blur.pass(
            device,
            queue,
            encoder,
            &last.1,
            &spare.1,
            [1.0 / w, 0.0],
            s,
            region,
        );
        blur.pass(
            device,
            queue,
            encoder,
            &spare.1,
            &last.1,
            [0.0, 1.0 / h],
            s,
            region,
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The blur is made over the frosted boxes and as far around them as it reads, at every half the same
    /// place; a box over the whole frame makes all of it, and the region never leaves a target.
    #[test]
    fn the_blur_is_made_where_the_boxes_read_it() {
        let hd = [2307, 1080];
        let levels = halvings(10.0, hd);
        let s = 10.0 / (1u32 << levels) as f32;
        let r = regions(hd, levels, s, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(
            r,
            vec![[0, 0, 1154, 540], [0, 0, 577, 270], [0, 0, 577, 270]],
            "the whole frame"
        );
        // A bar along the top, a fifth of the width in from each side.
        let r = regions(hd, levels, s, [0.2, 0.0, 0.8, 0.1]);
        let reach = 2 * ((3.0 * s).ceil() as u32 + 1) + 1;
        let last = r[levels as usize];
        assert_eq!(
            r[levels as usize - 1],
            last,
            "the blur passes write where the last half was made"
        );
        assert!(
            last[0] + reach <= (0.2 * 577.0) as u32
                && last[0] + last[2] >= (0.8 * 577.0f32).ceil() as u32 + reach,
            "{last:?}"
        );
        assert!(
            last[1] == 0 && last[3] >= (0.1 * 270.0f32).ceil() as u32 + reach,
            "{last:?}"
        );
        assert_eq!(
            r[0],
            [last[0] * 2, 0, last[2] * 2, last[3] * 2],
            "the first half: the same region, doubled"
        );
        assert!(
            (last[2] * last[3]) * 3 < 577 * 270,
            "a bar's blur is a fraction of the frame's: {last:?}"
        );
        // Never past a target, at the odd sizes halving leaves.
        for bounds in [[0.9, 0.9, 1.0, 1.0], [0.0, 0.5, 0.01, 1.0]] {
            let r = regions([1001, 333], 3, 2.5, bounds);
            let dims = [(501, 167), (251, 84), (126, 42), (126, 42)];
            for (s, (w, h)) in r.iter().zip(dims) {
                assert!(
                    s[0] + s[2] <= w && s[1] + s[3] <= h && s[2] > 0 && s[3] > 0,
                    "{s:?} in {w} × {h}"
                );
            }
        }
    }

    /// A frame is halved at least once, then until the blur's deviation fits in [`MAX_SIGMA_TEXELS`] of its
    /// texels — unless that would leave fewer than 16 pixels on the short side.
    #[test]
    fn a_wider_blur_runs_on_a_smaller_copy() {
        let hd = [2307, 1080];
        assert_eq!(halvings(2.0, hd), 1);
        assert_eq!(halvings(5.0, hd), 1);
        assert_eq!(
            halvings(10.0, hd),
            2,
            "a frosted panel's 10 px: a quarter, 2.5 texels"
        );
        assert_eq!(halvings(40.0, hd), 4);
        assert_eq!(
            halvings(40.0, [128, 64]),
            2,
            "a small frame stops at 16 px on its short side"
        );
        for sigma in [1.0, 10.0, 30.0] {
            let n = halvings(sigma, hd);
            assert!(sigma / (1u32 << n) as f32 <= MAX_SIGMA_TEXELS);
        }
    }
}
