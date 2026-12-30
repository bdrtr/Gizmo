//! The forward-only path's lit pipelines, built again off the frame.
//!
//! Those pipelines are built for what a scene has — reflection probes, a sun's shadow, the local
//! lights' maps and kinds, decals, rain, irradiance volumes ([`ForwardKey`]) — and built again when that changes, so a
//! scene pays per fragment only for what it has. On a phone that build is seconds: an Adreno 618 took
//! 11 s over everything a hot reload builds when Sovereignty started a match and the sun came in
//! (2026-12-07), the frame held the whole time, and Android ends an app whose window does not take a
//! touch for 5 s. So a change starts the build on a thread of its own ([`rebuild_forward_pipelines`])
//! and the frames go on drawing with the pipelines they have until [`poll_forward_pipelines`] puts
//! the new ones in. That is safe because the key changes only what the shaders compute, never the
//! groups they bind: a frame drawn with the old ones lacks a shadow or a light for a moment, nothing
//! worse — and what is drawn once and kept, a reflection probe, is drawn again when they are in
//! ([`ReflectionProbeGpu::behind`](crate::reflection::ReflectionProbeGpu::behind)). One build at a time; a key that changes again meanwhile is built when that one is in.
//!
//! The browser has no thread to spare for it: there the build is made at once, as before.
//!
//! A build let go is waited for ([`ForwardBuild`]'s `Drop`): a process that ends with a thread still
//! in the graphics driver crashes in it.

use super::{build_core_pipelines, CorePipelines, LayoutRefs, LightShape, ProbeShape, SceneState};
use crate::Renderer;

/// What the forward-only path's lit pipelines are built for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ForwardKey {
    probes: ProbeShape,
    sun_shadows: bool,
    local_light_maps: bool,
    lights: LightShape,
    decals: bool,
    rain: bool,
    irradiance: bool,
}

/// A build on its way: the key it is for, and where its pipelines arrive. (Never made in the
/// browser, which builds at once.)
pub(crate) struct ForwardBuild {
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    key: ForwardKey,
    #[cfg(not(target_arch = "wasm32"))]
    done: std::sync::mpsc::Receiver<CorePipelines>,
    #[cfg(not(target_arch = "wasm32"))]
    started: std::time::Instant,
    /// The thread that builds, until it is waited for.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Waits for the thread. A renderer dropped while it builds is mostly a process about to end, and
/// the driver's exit handlers would then take apart what the thread is using: NVIDIA's crashed
/// there (SIGSEGV, SIGABRT), after a test had passed, until 2026-12-11.
///
/// Not on Android. The process outlives its activity there, so the thread ends in peace; and the
/// system's own thread waits for the app's to return when the activity is destroyed, so seconds
/// spent here would be an app that does not respond.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
impl Drop for ForwardBuild {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            // (a build that panicked has said so, and the poll builds in its place)
            let _ = thread.join();
        }
    }
}

impl SceneState {
    /// The key the scene asks for now — what its `set_forward_*` calls last said.
    pub(crate) fn forward_key(&self) -> ForwardKey {
        ForwardKey {
            probes: self.forward_probes.shape,
            sun_shadows: self.forward_sun_shadows,
            local_light_maps: self.forward_local_light_maps,
            lights: self.forward_lights,
            decals: self.forward_decals_drawn,
            rain: self.forward_rain,
            irradiance: self.forward_irradiance,
        }
    }

    /// Whether lit pipelines for another key are being built.
    #[must_use]
    pub fn forward_pipelines_building(&self) -> bool {
        self.forward_build.is_some()
    }
}

/// The layouts a lit pipeline binds, owned, for a thread to build with.
struct Layouts {
    global: wgpu::BindGroupLayout,
    shadow: wgpu::BindGroupLayout,
    shadow_pass: wgpu::BindGroupLayout,
    texture: wgpu::BindGroupLayout,
    skeleton: wgpu::BindGroupLayout,
    instance: wgpu::BindGroupLayout,
    wire_color: wgpu::BindGroupLayout,
    #[cfg(not(gizmo_forward_only))]
    chop: wgpu::BindGroupLayout,
}

impl Layouts {
    fn of(scene: &SceneState) -> Self {
        Self {
            global: scene.global_bind_group_layout.clone(),
            shadow: scene.shadow_bind_group_layout.clone(),
            shadow_pass: scene.shadow_pass_bind_group_layout.clone(),
            texture: scene.texture_bind_group_layout.clone(),
            skeleton: scene.skeleton_bind_group_layout.clone(),
            instance: scene.instance_bind_group_layout.clone(),
            wire_color: scene.wire_color_layout.clone(),
            #[cfg(not(gizmo_forward_only))]
            chop: scene.water.chop.layout.clone(),
        }
    }

    /// The lit pipelines for `key`.
    fn build(&self, device: &wgpu::Device, key: ForwardKey) -> CorePipelines {
        let indirect = crate::irradiance::IrradianceState::layout(device);
        let refs = LayoutRefs {
            global: &self.global,
            shadow: &self.shadow,
            shadow_pass: &self.shadow_pass,
            texture: &self.texture,
            skeleton: &self.skeleton,
            instance: &self.instance,
            indirect: &indirect,
            wire_color: &self.wire_color,
            #[cfg(not(gizmo_forward_only))]
            chop: &self.chop,
        };
        build_core_pipelines(
            device,
            &refs,
            key.probes,
            key.sun_shadows,
            key.local_light_maps,
            key.lights,
            key.decals,
            key.rain,
            key.irradiance,
        )
    }
}

/// Builds the forward-only path's lit pipelines again for what the scene asks now
/// ([`SceneState::set_forward_sun_shadows`] and the others): on a thread of its own, the frames
/// drawing with the ones they have until [`poll_forward_pipelines`] puts them in. Nothing when they
/// are already built for it, or while another build is on its way (the poll starts the next). In the
/// browser, at once.
pub fn rebuild_forward_pipelines(renderer: &mut Renderer) {
    let key = renderer.scene.forward_key();
    if renderer.scene.forward_build.is_some() || key == renderer.scene.forward_built {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let layouts = Layouts::of(&renderer.scene);
        let device = renderer.device.clone();
        let (send, done) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("gizmo-forward-pipelines".into())
            .spawn(move || {
                // (a receiver gone — a hot reload built everything meanwhile — is no error)
                let _ = send.send(layouts.build(&device, key));
            });
        match spawned {
            Ok(_thread) => {
                renderer.scene.forward_build = Some(ForwardBuild {
                    key,
                    done,
                    started: std::time::Instant::now(),
                    #[cfg(not(target_os = "android"))]
                    thread: Some(_thread),
                });
                tracing::debug!(
                    ?key,
                    "[Pipeline] the forward path's lit pipelines building off the frame"
                );
            }
            Err(error) => {
                tracing::warn!(%error, "[Pipeline] no thread for the forward path's lit pipelines; built in the frame");
                let core = Layouts::of(&renderer.scene).build(&renderer.device, key);
                put_in(renderer, core, key);
            }
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let core = Layouts::of(&renderer.scene).build(&renderer.device, key);
        put_in(renderer, core, key);
    }
}

/// Puts in the lit pipelines [`rebuild_forward_pipelines`] built, once they are ready, and builds the
/// game's surfaces again with them; then, if the scene asks for another key by now, starts that.
/// Call it once a frame; nothing while nothing is building.
pub fn poll_forward_pipelines(renderer: &mut Renderer) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let Some(build) = renderer.scene.forward_build.as_ref() else {
            return;
        };
        let core = match build.done.try_recv() {
            Ok(core) => core,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                tracing::error!("[Pipeline] the forward path's lit pipelines' build ended without them; built in the frame");
                let key = build.key;
                renderer.scene.forward_build = None;
                let core = Layouts::of(&renderer.scene).build(&renderer.device, key);
                put_in(renderer, core, key);
                return;
            }
        };
        let (key, seconds) = (build.key, build.started.elapsed().as_secs_f32());
        renderer.scene.forward_build = None;
        put_in(renderer, core, key);
        tracing::info!(
            seconds,
            ?key,
            "[Pipeline] the forward path's lit pipelines built off the frame, put in"
        );
        rebuild_forward_pipelines(renderer);
    }
    #[cfg(target_arch = "wasm32")]
    let _ = renderer;
}

/// The lit pipelines for `key` in place, and the game's surfaces, composed from the same shader,
/// built again to match them.
fn put_in(renderer: &mut Renderer, core: CorePipelines, key: ForwardKey) {
    renderer.scene.core = core;
    renderer.scene.forward_built = key;
    renderer.custom_materials.rebuild_surfaces(
        &renderer.device,
        &renderer.scene,
        renderer.deferred.as_ref(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No thread is left in the driver when the process ends. A thread stands in for the driver's,
    /// so this holds on a machine without a GPU too.
    #[test]
    fn a_build_let_go_is_waited_for() {
        let ended = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (send, done) = std::sync::mpsc::channel();
        let thread = std::thread::spawn({
            let ended = ended.clone();
            move || {
                std::thread::sleep(std::time::Duration::from_millis(100));
                drop(send);
                ended.store(true, std::sync::atomic::Ordering::Release);
            }
        });
        drop(ForwardBuild {
            key: ForwardKey::default(),
            done,
            started: std::time::Instant::now(),
            thread: Some(thread),
        });
        assert!(ended.load(std::sync::atomic::Ordering::Acquire));
    }

    /// A key that changes is built on a thread and put in by a later poll; until then the scene keeps
    /// what it had, and a second change while the first builds waits its turn.
    #[test]
    fn a_new_key_is_built_off_the_frame_and_put_in_by_a_poll() {
        let _gpu = crate::test_gpu::gpu_lock();
        if !pollster::block_on(Renderer::headless_adapter_available()) {
            eprintln!("skipped: no GPU");
            return;
        }
        let mut renderer = pollster::block_on(Renderer::new_headless(64, 64, None));
        let before = renderer.scene.forward_built;
        assert_eq!(
            before,
            renderer.scene.forward_key(),
            "built for what the scene asks at the start"
        );

        assert!(renderer.scene.set_forward_rain(true));
        rebuild_forward_pipelines(&mut renderer);
        assert!(renderer.scene.forward_pipelines_building());
        assert_eq!(
            renderer.scene.forward_built, before,
            "the frames go on with the pipelines they have"
        );

        // A second change while the first builds: started only once that one is in.
        assert!(renderer.scene.set_forward_sun_shadows(true));
        rebuild_forward_pipelines(&mut renderer);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while renderer.scene.forward_built != renderer.scene.forward_key()
            || renderer.scene.forward_pipelines_building()
        {
            assert!(std::time::Instant::now() < deadline, "the builds came in");
            poll_forward_pipelines(&mut renderer);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(renderer.scene.forward_built.rain && renderer.scene.forward_built.sun_shadows);
    }
}
