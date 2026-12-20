//! Knowing that the GPU device is gone.
//!
//! A device can be taken away while a game runs: the driver resets, the machine wakes with another
//! GPU, a phone's browser reclaims a background tab's context — or the browser has only a software
//! adapter, which may be handed out and then destroyed at the first frame it is asked to show
//! (Chrome on Linux without hardware WebGPU, 2026-12-20: the device was lost at the first
//! `getCurrentTexture`). wgpu tells nobody unless asked. Until this module the renderer did not ask,
//! so the game went on drawing with a dead device and died some frames later at whatever call
//! happened to check — in the browser a `createBuffer` saying a 64-byte buffer was "too large",
//! which names neither the cause nor the place.
//!
//! [`DeviceLossWatch::watch`] asks: the renderer keeps one ([`Renderer::device_lost`](crate::Renderer::device_lost)),
//! and the windowed loop looks at it before each frame and stops with what the device said.

use std::sync::{Arc, OnceLock};

/// What the GPU said when it took the device away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceLost {
    /// The device was destroyed (by the browser or the driver's owner) rather than lost to a fault
    /// nobody named.
    pub destroyed: bool,
    /// The GPU's own words.
    pub message: String,
}

impl std::fmt::Display for DeviceLost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let how = if self.destroyed { "destroyed" } else { "lost" };
        write!(f, "the GPU device was {how}")?;
        if !self.message.is_empty() {
            write!(f, ": {}", self.message)?;
        }
        Ok(())
    }
}

/// Remembers the first loss a device reports. Cheap to clone; every clone sees the same loss.
#[derive(Clone, Debug, Default)]
pub struct DeviceLossWatch(Arc<OnceLock<DeviceLost>>);

impl DeviceLossWatch {
    /// Starts watching `device`. A device has one loss callback: watching it again replaces the
    /// earlier watch, which then never hears.
    #[must_use]
    pub fn watch(device: &wgpu::Device) -> Self {
        let watch = Self::default();
        let seen = watch.0.clone();
        device.set_device_lost_callback(move |reason, message| {
            // (not logged here: a device dropped at exit reports itself too, and that is no error —
            // whoever is still drawing asks `lost`)
            let _ = seen.set(DeviceLost {
                destroyed: matches!(reason, wgpu::DeviceLostReason::Destroyed),
                message,
            });
        });
        watch
    }

    /// The loss, once the device has reported one.
    #[must_use]
    pub fn lost(&self) -> Option<&DeviceLost> {
        self.0.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loss_reads_as_what_happened() {
        let destroyed = DeviceLost {
            destroyed: true,
            message: "Device was destroyed.".into(),
        };
        assert_eq!(
            destroyed.to_string(),
            "the GPU device was destroyed: Device was destroyed."
        );
        let unnamed = DeviceLost {
            destroyed: false,
            message: String::new(),
        };
        assert_eq!(unnamed.to_string(), "the GPU device was lost");
    }

    /// The renderer notices its device going away, and says nothing while it is there.
    #[test]
    fn a_renderer_knows_its_device_is_gone() {
        let _gpu = crate::test_gpu::gpu_lock();
        if !pollster::block_on(crate::Renderer::headless_adapter_available()) {
            eprintln!("skipping a_renderer_knows_its_device_is_gone: no GPU adapter");
            return;
        }
        let renderer = pollster::block_on(crate::Renderer::new_headless(64, 64, None));
        let _ = renderer.device.poll(wgpu::PollType::Poll);
        assert_eq!(renderer.device_lost(), None, "a live device is not lost");

        renderer.device.destroy();
        let _ = renderer.device.poll(wgpu::PollType::Poll);
        let lost = renderer
            .device_lost()
            .expect("a destroyed device is reported lost");
        assert!(lost.destroyed, "{lost:?}");
    }
}
