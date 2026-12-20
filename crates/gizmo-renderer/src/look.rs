//! The look a game gives the renderer, as one value: taken, and put back.
//!
//! A game dresses the renderer where it starts — a fog, a sky, its bloom and tone curve — and the
//! renderer outlives it where an editor plays the game and stops it: the worlds are swapped, the
//! renderer is one. Gizmo Studio's ⏹ gave the edited world back and left the game's fog and sky on
//! the editor's own view (Fenerci under ▶, 2026-12-20). [`Renderer::look`](crate::Renderer::look)
//! before ▶ and [`Renderer::set_look`](crate::Renderer::set_look) after ⏹ is the way back.
//!
//! What is in it is what a game sets as plain values. Not in it: what the renderer builds (its
//! passes, an environment map's textures), and what belongs to the window (the render budget).

/// The renderer's look — see the [module](self).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RendererLook {
    /// [`Renderer::fog`](crate::Renderer::fog).
    pub fog: Option<crate::frame_uniforms::Fog>,
    /// [`Renderer::sky`](crate::Renderer::sky).
    pub sky: Option<crate::frame_uniforms::Sky>,
    /// [`Renderer::wetness`](crate::Renderer::wetness).
    pub wetness: Option<crate::frame_uniforms::Wetness>,
    /// [`Renderer::outline`](crate::Renderer::outline).
    pub outline: Option<crate::outline::Outline>,
    /// [`Renderer::rainfall`](crate::Renderer::rainfall).
    pub rainfall: Option<crate::rain::Rainfall>,
    /// [`Renderer::shadow_settings`](crate::Renderer::shadow_settings).
    pub shadow_settings: crate::csm::ShadowSettings,
    /// [`Renderer::deband_dither`](crate::Renderer::deband_dither).
    pub deband_dither: bool,
    /// [`Renderer::environment_preset`](crate::Renderer::environment_preset).
    pub environment_preset: u32,
    /// [`Renderer::environment_blend_t`](crate::Renderer::environment_blend_t).
    pub environment_blend_t: f32,
    /// [`Renderer::tonemap_curve`](crate::Renderer::tonemap_curve).
    pub tonemap_curve: crate::gpu_types::TonemapCurve,
    /// [`Renderer::tonemap_white_point`](crate::Renderer::tonemap_white_point).
    pub tonemap_white_point: f32,
    /// [`Renderer::bloom_intensity`](crate::Renderer::bloom_intensity).
    pub bloom_intensity: f32,
    /// [`Renderer::bloom_threshold`](crate::Renderer::bloom_threshold).
    pub bloom_threshold: f32,
    /// [`Renderer::bloom_scatter`](crate::Renderer::bloom_scatter).
    pub bloom_scatter: f32,
    /// [`Renderer::bloom_softness`](crate::Renderer::bloom_softness).
    pub bloom_softness: f32,
    /// [`Renderer::bloom_energy_conserving`](crate::Renderer::bloom_energy_conserving).
    pub bloom_energy_conserving: bool,
    /// [`Renderer::lens_flare`](crate::Renderer::lens_flare).
    pub lens_flare: crate::post_process::LensFlare,
    /// [`Renderer::dof_enabled`](crate::Renderer::dof_enabled).
    pub dof_enabled: bool,
    /// [`Renderer::dof_focus_dist`](crate::Renderer::dof_focus_dist).
    pub dof_focus_dist: f32,
    /// [`Renderer::dof_focus_range`](crate::Renderer::dof_focus_range).
    pub dof_focus_range: f32,
}

impl crate::Renderer {
    /// The look as it is now.
    #[must_use]
    pub fn look(&self) -> RendererLook {
        RendererLook {
            fog: self.fog,
            sky: self.sky,
            wetness: self.wetness,
            outline: self.outline,
            rainfall: self.rainfall,
            shadow_settings: self.shadow_settings,
            deband_dither: self.deband_dither,
            environment_preset: self.environment_preset,
            environment_blend_t: self.environment_blend_t,
            tonemap_curve: self.tonemap_curve,
            tonemap_white_point: self.tonemap_white_point,
            bloom_intensity: self.bloom_intensity,
            bloom_threshold: self.bloom_threshold,
            bloom_scatter: self.bloom_scatter,
            bloom_softness: self.bloom_softness,
            bloom_energy_conserving: self.bloom_energy_conserving,
            lens_flare: self.lens_flare,
            dof_enabled: self.dof_enabled,
            dof_focus_dist: self.dof_focus_dist,
            dof_focus_range: self.dof_focus_range,
        }
    }

    /// Puts `look` back. A sky that changes has the environment drawn from it again.
    pub fn set_look(&mut self, look: &RendererLook) {
        if self.sky != look.sky {
            self.environment_map_dirty = true;
        }
        self.sky = look.sky;
        self.fog = look.fog;
        self.wetness = look.wetness;
        self.outline = look.outline;
        self.rainfall = look.rainfall;
        self.shadow_settings = look.shadow_settings;
        self.deband_dither = look.deband_dither;
        self.environment_preset = look.environment_preset;
        self.environment_blend_t = look.environment_blend_t;
        self.tonemap_curve = look.tonemap_curve;
        self.tonemap_white_point = look.tonemap_white_point;
        self.bloom_intensity = look.bloom_intensity;
        self.bloom_threshold = look.bloom_threshold;
        self.bloom_scatter = look.bloom_scatter;
        self.bloom_softness = look.bloom_softness;
        self.bloom_energy_conserving = look.bloom_energy_conserving;
        self.lens_flare = look.lens_flare;
        self.dof_enabled = look.dof_enabled;
        self.dof_focus_dist = look.dof_focus_dist;
        self.dof_focus_range = look.dof_focus_range;
    }
}

#[cfg(test)]
mod tests {
    /// A look taken, the renderer dressed otherwise, the look put back: as it was.
    #[test]
    fn a_look_put_back_is_the_look_that_was_taken() {
        let _gpu = crate::test_gpu::gpu_lock();
        if !pollster::block_on(crate::Renderer::headless_adapter_available()) {
            eprintln!("skipping a_look_put_back_is_the_look_that_was_taken: no GPU adapter");
            return;
        }
        let mut renderer = pollster::block_on(crate::Renderer::new_headless(64, 64, None));
        let before = renderer.look();

        renderer.fog = Some(crate::frame_uniforms::Fog::new([0.1, 0.2, 0.4], 0.06));
        let night =
            crate::frame_uniforms::Sky::gradient([0.0, 0.0, 0.1], [0.1, 0.1, 0.3], [0.0, 0.0, 0.0]);
        assert_ne!(
            before.sky,
            Some(night),
            "the test's sky is not the one it starts with"
        );
        renderer.sky = Some(night);
        renderer.bloom_intensity += 1.0;
        renderer.dof_enabled = !renderer.dof_enabled;
        renderer.environment_map_dirty = false;
        assert_ne!(renderer.look(), before, "the game's look is another one");

        renderer.set_look(&before);
        assert_eq!(renderer.look(), before);
        assert!(
            renderer.environment_map_dirty,
            "a sky that changed is drawn into the environment again"
        );
    }
}
